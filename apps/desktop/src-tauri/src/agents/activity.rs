//! Reads and trims `agents-activity.jsonl`, the content-free log each
//! `yapstack-mcp` process appends one line to per request (OD8).

use std::io::ErrorKind;
use std::path::Path;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use specta::Type;
use yapstack_library::agents::ACTIVITY_FILE;

/// The log keeps at most this many lines, none older than [`KEEP_DAYS`].
const KEEP_LINES: usize = 2_000;
const KEEP_DAYS: i64 = 30;
/// Requests Settings → Agents lists.
const RECENT: usize = 50;

#[derive(Deserialize)]
struct Line {
    at: DateTime<Utc>,
    client: String,
    tool: Option<String>,
    prompt: Option<String>,
    resource: Option<String>,
    ok: bool,
    results: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RequestKind {
    Tool,
    Prompt,
    Resource,
}

/// One request, by name only: never a query or library text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentRequest {
    pub at: String,
    pub client: String,
    pub kind: RequestKind,
    pub name: String,
    pub ok: bool,
    pub results: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentActivity {
    /// Newest first.
    pub recent: Vec<AgentRequest>,
    /// Client ids with a request in the last 7 days, most recent first.
    pub clients_this_week: Vec<String>,
}

impl Line {
    fn request(self) -> Option<AgentRequest> {
        let (kind, name) = match (self.tool, self.prompt, self.resource) {
            (Some(name), None, None) => (RequestKind::Tool, name),
            (None, Some(name), None) => (RequestKind::Prompt, name),
            (None, None, Some(name)) => (RequestKind::Resource, name),
            _ => return None,
        };
        Some(AgentRequest {
            at: self.at.to_rfc3339(),
            client: self.client,
            kind,
            name,
            ok: self.ok,
            results: self.results,
        })
    }
}

/// Reads the log and trims it to the last [`KEEP_LINES`] lines from the
/// last [`KEEP_DAYS`] days. A server appending during the rewrite can lose
/// that one line; trimming only happens when there is something to drop.
pub fn read(app_dir: &Path, now: DateTime<Utc>) -> std::io::Result<AgentActivity> {
    let path = app_dir.join(ACTIVITY_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(AgentActivity::default()),
        Err(e) => return Err(e),
    };
    let cutoff = now - Duration::days(KEEP_DAYS);
    let mut kept: Vec<(&str, Line)> = text
        .lines()
        .filter_map(|raw| Some((raw, serde_json::from_str::<Line>(raw).ok()?)))
        .filter(|(_, line)| line.at >= cutoff)
        .collect();
    if kept.len() > KEEP_LINES {
        kept.drain(..kept.len() - KEEP_LINES);
    }
    if kept.len() != text.lines().count() {
        let trimmed: String = kept.iter().map(|(raw, _)| format!("{raw}\n")).collect();
        let tmp = app_dir.join(format!("{ACTIVITY_FILE}.tmp"));
        std::fs::write(&tmp, trimmed)?;
        std::fs::rename(&tmp, &path)?;
    }

    let week_ago = now - Duration::days(7);
    let mut activity = AgentActivity::default();
    for (_, line) in kept.into_iter().rev() {
        if line.at >= week_ago && !activity.clients_this_week.contains(&line.client) {
            activity.clients_this_week.push(line.client.clone());
        }
        if activity.recent.len() < RECENT {
            activity.recent.extend(line.request());
        }
    }
    Ok(activity)
}

/// Empties the log. Servers keep appending to the same file.
pub fn clear(app_dir: &Path) -> std::io::Result<()> {
    match std::fs::File::options()
        .write(true)
        .truncate(true)
        .open(app_dir.join(ACTIVITY_FILE))
    {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        other => other.map(drop),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(at: &str, client: &str, what: &str) -> String {
        format!(
            r#"{{"at":"{at}","client":"{client}",{what},"ok":true,"results":2,"ids":["a","b"]}}"#
        )
    }

    fn now() -> DateTime<Utc> {
        "2026-12-04T12:00:00Z".parse().unwrap()
    }

    #[test]
    fn lists_requests_newest_first_by_name_only() {
        let dir = tempfile::tempdir().unwrap();
        let log = [
            line("2026-11-20T09:00:00Z", "codex", r#""tool":"list_sessions""#),
            line("2026-12-03T09:00:00Z", "cursor", r#""prompt":"recap-day""#),
            line(
                "2026-12-04T10:00:00Z",
                "claude-code",
                r#""resource":"session""#,
            ),
            "not json".to_owned(),
        ]
        .join("\n");
        std::fs::write(dir.path().join(ACTIVITY_FILE), log).unwrap();

        let activity = read(dir.path(), now()).unwrap();
        let names: Vec<_> = activity
            .recent
            .iter()
            .map(|r| (r.client.as_str(), r.kind, r.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("claude-code", RequestKind::Resource, "session"),
                ("cursor", RequestKind::Prompt, "recap-day"),
                ("codex", RequestKind::Tool, "list_sessions"),
            ]
        );
        assert_eq!(activity.recent[0].results, 2);
        assert_eq!(activity.clients_this_week, ["claude-code", "cursor"]);
    }

    #[test]
    fn trims_old_and_excess_lines() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = vec![line("2026-10-01T09:00:00Z", "codex", r#""tool":"old""#)];
        log.extend((0..KEEP_LINES + 5).map(|_| {
            line(
                "2026-12-04T09:00:00Z",
                "cursor",
                r#""tool":"search_library""#,
            )
        }));
        std::fs::write(dir.path().join(ACTIVITY_FILE), log.join("\n")).unwrap();

        let activity = read(dir.path(), now()).unwrap();
        assert_eq!(activity.recent.len(), RECENT);
        let kept = std::fs::read_to_string(dir.path().join(ACTIVITY_FILE)).unwrap();
        assert_eq!(kept.lines().count(), KEEP_LINES);
        assert!(!kept.contains("\"old\""));
    }

    #[test]
    fn clear_empties_the_log_and_a_missing_log_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path(), now()).unwrap(), AgentActivity::default());
        clear(dir.path()).unwrap();
        std::fs::write(
            dir.path().join(ACTIVITY_FILE),
            line(
                "2026-12-04T09:00:00Z",
                "cursor",
                r#""tool":"search_library""#,
            ),
        )
        .unwrap();
        clear(dir.path()).unwrap();
        assert_eq!(read(dir.path(), now()).unwrap(), AgentActivity::default());
    }
}
