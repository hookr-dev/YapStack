//! Reads, follows and trims `agents-activity.jsonl`, the content-free log each
//! `yapstack-mcp` process appends one line to per request (OD8).

use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use specta::Type;
use yapstack_library::agents::{client_key, ACTIVITY_FILE};

use super::handshake::STATUS_TOOL;

/// The app shows at most this many lines, none older than [`KEEP_DAYS`].
const KEEP_LINES: usize = 2_000;
const KEEP_DAYS: i64 = 30;
/// How far past those limits the file may grow before it is rewritten. A
/// server appending during a rewrite can lose that line, so a full log isn't
/// rewritten for every request.
const SLACK_LINES: usize = 200;
const SLACK_DAYS: i64 = 1;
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

fn parse(raw: &str) -> Option<Line> {
    serde_json::from_str(raw).ok()
}

impl Line {
    /// Whether it returned library data. A status check, a prompt and the
    /// skill's own pages don't.
    fn is_read(&self) -> bool {
        self.ok
            && (self.tool.as_ref().is_some_and(|t| t != STATUS_TOOL)
                || self.resource.as_ref().is_some_and(|r| r != "skill"))
    }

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

/// The app's one reader of the log. Trims and clears go through it too, so
/// [`ActivityLog::poll`] always knows which lines it has seen.
pub struct ActivityLog {
    path: PathBuf,
    /// Length of the log up to the last line seen. `None` before the first
    /// read: what is there by then is history, not news.
    seen: Option<usize>,
    /// Seen by [`ActivityLog::read`], not returned by a poll yet.
    unreported: Vec<AgentRequest>,
    last_read: HashMap<&'static str, DateTime<Utc>>,
}

impl ActivityLog {
    pub fn new(app_dir: &Path) -> Self {
        ActivityLog {
            path: app_dir.join(ACTIVITY_FILE),
            seen: None,
            unreported: Vec::new(),
            last_read: HashMap::new(),
        }
    }

    /// When `client` last read something from the library, as far back as the
    /// log goes.
    pub fn last_read(&self, client: &str) -> Option<DateTime<Utc>> {
        self.last_read.get(client).copied()
    }

    /// The requests logged since the last poll, oldest first. Opens the log
    /// only when its length changed.
    pub fn poll(&mut self, now: DateTime<Utc>) -> std::io::Result<Vec<AgentRequest>> {
        let Some(seen) = self.seen else {
            self.read(now)?;
            return Ok(Vec::new());
        };
        let len = match std::fs::metadata(&self.path) {
            Ok(meta) => meta.len() as usize,
            Err(e) if e.kind() == ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };
        if len < seen {
            // Something other than the app shortened it.
            self.seen = Some(len);
        } else if len > seen {
            let mut file = File::open(&self.path)?;
            file.seek(SeekFrom::Start(seen as u64))?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            // A line still being written waits for the next poll.
            let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
            self.notice(&bytes[..end]);
            self.seen = Some(seen + end);
        }
        Ok(std::mem::take(&mut self.unreported))
    }

    fn notice(&mut self, bytes: &[u8]) {
        for line in String::from_utf8_lossy(bytes).lines().filter_map(parse) {
            self.note_read(&line);
            self.unreported.extend(line.request());
        }
    }

    fn note_read(&mut self, line: &Line) {
        if line.is_read() {
            let at = self.last_read.entry(client_key(&line.client)).or_default();
            *at = line.at.max(*at);
        }
    }

    /// Reads the last [`KEEP_LINES`] lines from the last [`KEEP_DAYS`] days.
    /// Rewrites the log without the rest on the first read after launch, then
    /// only once it is past the limits by the slack.
    pub fn read(&mut self, now: DateTime<Utc>) -> std::io::Result<AgentActivity> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                self.seen = Some(0);
                return Ok(AgentActivity::default());
            }
            Err(e) => return Err(e),
        };
        let new = self.seen.and_then(|seen| text.as_bytes().get(seen..));
        self.notice(new.unwrap_or_default());
        let first = self.seen.is_none();
        self.seen = Some(text.len());

        let cutoff = now - Duration::days(KEEP_DAYS);
        let total = text.lines().count();
        let mut kept: Vec<(&str, Line)> = text
            .lines()
            .filter_map(|raw| Some((raw, parse(raw)?)))
            .collect();
        let long_expired = cutoff - Duration::days(SLACK_DAYS);
        let overdue =
            total > KEEP_LINES + SLACK_LINES || kept.iter().any(|(_, l)| l.at < long_expired);
        kept.retain(|(_, line)| line.at >= cutoff);
        if kept.len() > KEEP_LINES {
            kept.drain(..kept.len() - KEEP_LINES);
        }
        if overdue || (first && kept.len() != total) {
            let trimmed: String = kept.iter().map(|(raw, _)| format!("{raw}\n")).collect();
            let tmp = self.path.with_extension("jsonl.tmp");
            std::fs::write(&tmp, &trimmed)?;
            std::fs::rename(&tmp, &self.path)?;
            self.seen = Some(trimmed.len());
        }

        let week_ago = now - Duration::days(7);
        let mut activity = AgentActivity::default();
        for (_, line) in kept.into_iter().rev() {
            self.note_read(&line);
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
    pub fn clear(&mut self) -> std::io::Result<()> {
        match File::options().write(true).truncate(true).open(&self.path) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        self.seen = Some(0);
        self.unreported.clear();
        self.last_read.clear();
        Ok(())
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

    fn log(dir: &tempfile::TempDir) -> ActivityLog {
        ActivityLog::new(dir.path())
    }

    fn now() -> DateTime<Utc> {
        "2026-12-04T12:00:00Z".parse().unwrap()
    }

    #[test]
    fn lists_requests_newest_first_by_name_only() {
        let dir = tempfile::tempdir().unwrap();
        let lines = [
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
        std::fs::write(dir.path().join(ACTIVITY_FILE), lines).unwrap();

        let activity = log(&dir).read(now()).unwrap();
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
        let mut lines = vec![line("2026-10-01T09:00:00Z", "codex", r#""tool":"old""#)];
        lines.extend((0..KEEP_LINES + 5).map(|_| {
            line(
                "2026-12-04T09:00:00Z",
                "cursor",
                r#""tool":"search_library""#,
            )
        }));
        std::fs::write(dir.path().join(ACTIVITY_FILE), lines.join("\n")).unwrap();

        let activity = log(&dir).read(now()).unwrap();
        assert_eq!(activity.recent.len(), RECENT);
        let kept = std::fs::read_to_string(dir.path().join(ACTIVITY_FILE)).unwrap();
        assert_eq!(kept.lines().count(), KEEP_LINES);
        assert!(!kept.contains("\"old\""));
    }

    #[test]
    fn a_full_log_is_rewritten_only_once_past_the_slack() {
        let dir = tempfile::tempdir().unwrap();
        let recent = line("2026-12-04T09:00:00Z", "cursor", SEARCH) + "\n";
        append(&dir, &recent.repeat(KEEP_LINES));
        let mut log = log(&dir);
        log.read(now()).unwrap();
        let lines = || {
            let text = std::fs::read_to_string(dir.path().join(ACTIVITY_FILE)).unwrap();
            text.lines().count()
        };

        for added in 1..=SLACK_LINES {
            append(&dir, &recent);
            log.read(now()).unwrap();
            assert_eq!(lines(), KEEP_LINES + added);
        }
        append(&dir, &recent);
        log.read(now()).unwrap();
        assert_eq!(lines(), KEEP_LINES);
        assert_eq!(log.poll(now()).unwrap().len(), SLACK_LINES + 1);
    }

    #[test]
    fn lines_past_the_cap_are_not_shown_while_they_wait_for_a_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = log(&dir);
        log.read(now()).unwrap();
        append(
            &dir,
            &(line("2026-12-04T08:00:00Z", "codex", SEARCH) + "\n"),
        );
        let cursor = line("2026-12-04T09:00:00Z", "cursor", SEARCH) + "\n";
        append(&dir, &cursor.repeat(KEEP_LINES));
        assert_eq!(log.read(now()).unwrap().clients_this_week, ["cursor"]);
    }

    #[test]
    fn expired_lines_are_hidden_at_once_and_removed_a_day_later_or_at_launch() {
        let dir = tempfile::tempdir().unwrap();
        append(
            &dir,
            &(line("2026-11-04T18:00:00Z", "codex", SEARCH) + "\n"),
        );
        let on_disk = || std::fs::read_to_string(dir.path().join(ACTIVITY_FILE)).unwrap();
        let mut running = log(&dir);
        assert_eq!(running.read(now()).unwrap().recent.len(), 1);

        let expired = now() + Duration::hours(12);
        assert!(running.read(expired).unwrap().recent.is_empty());
        assert!(!on_disk().is_empty(), "within the slack");
        let kept = on_disk();
        log(&dir).read(expired).unwrap();
        assert!(on_disk().is_empty(), "removed at launch");

        std::fs::write(dir.path().join(ACTIVITY_FILE), kept).unwrap();
        running.read(expired + Duration::days(1)).unwrap();
        assert!(on_disk().is_empty(), "removed past the slack");
    }

    #[test]
    fn clear_empties_the_log_and_a_missing_log_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(log(&dir).read(now()).unwrap(), AgentActivity::default());
        log(&dir).clear().unwrap();
        std::fs::write(
            dir.path().join(ACTIVITY_FILE),
            line(
                "2026-12-04T09:00:00Z",
                "cursor",
                r#""tool":"search_library""#,
            ),
        )
        .unwrap();
        log(&dir).clear().unwrap();
        assert_eq!(log(&dir).read(now()).unwrap(), AgentActivity::default());
    }

    const SEARCH: &str = r#""tool":"search_library""#;

    fn append(dir: &tempfile::TempDir, text: &str) {
        use std::io::Write;
        File::options()
            .create(true)
            .append(true)
            .open(dir.path().join(ACTIVITY_FILE))
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }

    fn polled(log: &mut ActivityLog) -> Vec<String> {
        let new = log.poll(now()).unwrap();
        new.into_iter().map(|r| r.client).collect()
    }

    #[test]
    fn poll_reports_only_lines_added_since_launch() {
        let dir = tempfile::tempdir().unwrap();
        let at = "2026-12-04T11:00:00Z";
        append(&dir, &(line(at, "codex", SEARCH) + "\n"));
        let mut log = log(&dir);
        assert!(polled(&mut log).is_empty(), "history is not replayed");

        append(&dir, &(line(at, "cursor", SEARCH) + "\n"));
        let half_written = line(at, "windsurf", SEARCH) + "\n";
        let (start, rest) = half_written.split_at(20);
        append(&dir, start);
        assert_eq!(polled(&mut log), ["cursor"]);
        assert!(polled(&mut log).is_empty(), "half a line waits");
        append(&dir, rest);
        assert_eq!(polled(&mut log), ["windsurf"]);
        assert!(polled(&mut log).is_empty());
    }

    #[test]
    fn poll_starts_from_nothing_when_there_is_no_log_yet() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = log(&dir);
        assert!(polled(&mut log).is_empty());
        append(
            &dir,
            &(line("2026-12-04T11:00:00Z", "cursor", SEARCH) + "\n"),
        );
        assert_eq!(polled(&mut log), ["cursor"]);
    }

    #[test]
    fn poll_survives_a_trim_that_leaves_the_log_as_long_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = log(&dir);
        append(
            &dir,
            &(line("2026-10-01T09:00:00Z", "aaaaaa", SEARCH) + "\n"),
        );
        append(
            &dir,
            &(line("2026-12-04T09:00:00Z", "codex", SEARCH) + "\n"),
        );
        log.seen = Some(0);
        assert_eq!(polled(&mut log).len(), 2);

        // Added before the trim: seen by `read`, reported by the next poll.
        append(
            &dir,
            &(line("2026-12-04T09:00:00Z", "cursor", SEARCH) + "\n"),
        );
        assert_eq!(log.read(now()).unwrap().recent.len(), 2);
        append(
            &dir,
            &(line("2026-12-04T09:00:00Z", "windsurf", SEARCH) + "\n"),
        );
        assert_eq!(polled(&mut log), ["cursor", "windsurf"]);
        assert!(polled(&mut log).is_empty());
    }

    #[test]
    fn poll_survives_clearing_in_the_app_and_outside_it() {
        let dir = tempfile::tempdir().unwrap();
        let at = "2026-12-04T11:00:00Z";
        let mut log = log(&dir);
        polled(&mut log);
        append(&dir, &(line(at, "codex", SEARCH) + "\n"));
        log.clear().unwrap();
        append(&dir, &(line(at, "cursor", SEARCH) + "\n"));
        assert_eq!(polled(&mut log), ["cursor"]);

        append(&dir, &(line(at, "codex", SEARCH) + "\n"));
        log.read(now()).unwrap();
        log.clear().unwrap();
        assert!(polled(&mut log).is_empty(), "read, then cleared");

        append(&dir, &(line(at, "cursor", SEARCH) + "\n"));
        polled(&mut log);
        std::fs::write(dir.path().join(ACTIVITY_FILE), "").unwrap();
        assert!(polled(&mut log).is_empty());
        append(&dir, &(line(at, "windsurf", SEARCH) + "\n"));
        assert_eq!(polled(&mut log), ["windsurf"]);
    }

    #[test]
    fn last_read_counts_only_reads_that_returned_library_data() {
        let dir = tempfile::tempdir().unwrap();
        let day = |hour: &str| format!("2026-12-04T{hour}:00:00Z");
        let failed = line(&day("11"), "cursor", SEARCH).replace("true", "false");
        for text in [
            line(&day("08"), "cursor", SEARCH),
            line(&day("09"), "cursor", r#""tool":"yapstack_status""#),
            line(&day("10"), "cursor", r#""prompt":"recap-day""#),
            line(&day("10"), "cursor", r#""resource":"skill""#),
            failed,
            line(&day("09"), "some new app", r#""resource":"session""#),
        ] {
            append(&dir, &(text + "\n"));
        }
        let mut log = log(&dir);
        log.poll(now()).unwrap();
        let hour = |hour: &str| Some(day(hour).parse::<DateTime<Utc>>().unwrap());
        assert_eq!(log.last_read("cursor"), hour("08"));
        assert_eq!(log.last_read("other"), hour("09"));
        assert_eq!(log.last_read("codex"), None);

        append(&dir, &(line(&day("12"), "cursor", SEARCH) + "\n"));
        log.poll(now()).unwrap();
        assert_eq!(log.last_read("cursor"), hour("12"));
        log.clear().unwrap();
        assert_eq!(log.last_read("cursor"), None);
    }
}
