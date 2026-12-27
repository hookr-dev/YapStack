//! The person's own stats for the Stats page and Dictation History. Worked out
//! in `yapstack_library::stats`; unrelated to the anonymous product analytics.

use rusqlite::Connection;
use serde::Serialize;
use specta::Type;
use tauri::State;
use yapstack_library::stats;

use crate::db_service::{DbService, DbServiceState};

/// Dates are local days, `YYYY-MM-DD`.
#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PersonalStats {
    /// Whether there is any dictation or recording at all, however old.
    pub has_dictations: bool,
    pub has_recordings: bool,
    pub this_week: StatsPeriod,
    /// This week and the three before it.
    pub four_weeks: StatsPeriod,
    /// Every day of the four weeks up to today, oldest first, from a Monday.
    pub days: Vec<StatsDay>,
    pub pace: StatsPace,
    /// The recordings of the four weeks, newest first.
    pub recordings: Vec<StatsRecording>,
}

#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StatsPeriod {
    pub start: String,
    /// Days so far, today included.
    pub days: u32,
    pub dictations: u32,
    pub words: u32,
    pub active_days: u32,
    pub recordings: u32,
    pub recorded_seconds: f64,
}

#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StatsDay {
    pub date: String,
    pub dictations: u32,
    pub words: u32,
    /// 0 without a dictation, else 1 to 3 by how many words.
    pub level: u8,
    /// The day as a half-open span of database timestamps.
    pub start_utc: String,
    pub end_utc: String,
}

#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StatsPace {
    /// Null until there is enough to go on.
    pub words_per_minute: Option<u32>,
    /// How many dictations it covers.
    pub dictations: u32,
}

#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StatsRecording {
    pub id: String,
    pub title: String,
    pub date: String,
    pub seconds: f64,
}

impl From<stats::Period> for StatsPeriod {
    fn from(p: stats::Period) -> Self {
        StatsPeriod {
            start: p.start.to_string(),
            days: p.days,
            dictations: p.dictations,
            words: p.words,
            active_days: p.active_days,
            recordings: p.recordings,
            recorded_seconds: p.recorded_seconds,
        }
    }
}

impl From<stats::Stats> for PersonalStats {
    fn from(s: stats::Stats) -> Self {
        PersonalStats {
            has_dictations: s.has_dictations,
            has_recordings: s.has_recordings,
            this_week: s.this_week.into(),
            four_weeks: s.four_weeks.into(),
            days: s
                .days
                .into_iter()
                .map(|d| StatsDay {
                    date: d.date.to_string(),
                    dictations: d.dictations,
                    words: d.words,
                    level: d.level,
                    start_utc: d.start_utc,
                    end_utc: d.end_utc,
                })
                .collect(),
            pace: StatsPace {
                words_per_minute: s.pace.words_per_minute,
                dictations: s.pace.dictations,
            },
            recordings: s
                .recordings
                .into_iter()
                .map(|r| StatsRecording {
                    id: r.id,
                    title: r.title,
                    date: r.date.to_string(),
                    seconds: r.seconds,
                })
                .collect(),
        }
    }
}

/// The error is a string, as `db_select`'s is: the frontend retries both by it.
fn run(db: &DbService) -> Result<PersonalStats, String> {
    let read = |conn: &Connection| stats::stats(conn, &chrono::Local::now());
    db.read(read)
        .map_err(|e| e.to_string())?
        .map(Into::into)
        .map_err(|e| e.to_string())
}

/// How much the person dictated and recorded in the last four weeks. Read-only.
#[tauri::command]
#[specta::specta]
pub async fn get_personal_stats(
    service: State<'_, DbServiceState>,
) -> Result<PersonalStats, String> {
    let db = service.inner().clone();
    tokio::task::spawn_blocking(move || run(&db))
        .await
        .map_err(|e| e.to_string())?
        .inspect_err(|e| tracing::warn!("stats failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_open_library() {
        let dir = tempfile::tempdir().unwrap();
        let db = DbService::open(&dir.path().join("yapstack.db")).unwrap();
        for sql in [
            "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, \
             output_action) VALUES ('d', 's', 'Mail', 'um the budget', 'Budget.', 'paste')",
            "INSERT INTO sessions (id, title, status, duration_seconds) \
             VALUES ('s', 'Monday', 'completed', 90)",
        ] {
            db.execute(sql, &[]).unwrap();
        }
        let stats = serde_json::to_value(run(&db).unwrap()).unwrap();
        assert_eq!(stats["thisWeek"]["words"], 3);
        assert_eq!(
            stats["days"].as_array().unwrap().last().unwrap()["level"],
            3
        );
        assert_eq!(stats["pace"]["wordsPerMinute"], serde_json::Value::Null);
        assert_eq!(stats["recordings"][0]["seconds"], 90.0);
    }
}
