//! The person's own stats for the Stats page and Dictation History. Worked out
//! in `yapstack_library::stats`; unrelated to the anonymous product analytics.

use rusqlite::Connection;
use serde::Serialize;
use specta::Type;
use tauri::State;
use yapstack_library::{conversation, stats};
use yapstack_schema::DeviceType;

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
    pub dictations: u32,
    pub words: u32,
    /// How long the dictations that have a length ran, and how many those are.
    pub dictated_seconds: f64,
    pub timed_dictations: u32,
    /// Only devices with words, the unknown last.
    pub devices: Vec<StatsDeviceWords>,
    pub recordings: u32,
    pub recorded_seconds: f64,
}

#[derive(Clone, Copy, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum StatsDevice {
    Mac,
    Windows,
    Iphone,
}

#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StatsDeviceWords {
    /// Null where the device isn't known.
    pub device: Option<StatsDevice>,
    pub words: u32,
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

impl From<stats::DeviceWords> for StatsDeviceWords {
    fn from(d: stats::DeviceWords) -> Self {
        StatsDeviceWords {
            device: d.device.map(|device| match device {
                DeviceType::Mac => StatsDevice::Mac,
                DeviceType::Windows => StatsDevice::Windows,
                DeviceType::Iphone => StatsDevice::Iphone,
            }),
            words: d.words,
        }
    }
}

impl From<stats::Period> for StatsPeriod {
    fn from(p: stats::Period) -> Self {
        StatsPeriod {
            start: p.start.to_string(),
            dictations: p.dictations,
            words: p.words,
            dictated_seconds: p.dictated_seconds,
            timed_dictations: p.timed_dictations,
            devices: p.devices.into_iter().map(Into::into).collect(),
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

/// The person's own part in one recorded call, or why there is nothing to say.
#[derive(Clone, Debug, PartialEq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SessionStats {
    Share {
        /// The person's speech in all speech, from 0 to 1.
        share: f64,
        /// Their usual share in their other calls. Null until there are enough.
        usual: Option<UsualShare>,
    },
    Without {
        reason: WithoutStats,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum WithoutStats {
    NotRecorded,
    NothingSaid,
    /// Recorded on an iPhone, with everyone in one line.
    OneTrack,
    /// Only the microphone was recorded.
    OnlyYou,
    /// Only the system audio was recorded.
    OnlyOthers,
    /// Both were recorded, but no line shown is the person's.
    NoneFromYou,
    NoneFromOthers,
    Short,
    LittleSpeech,
    /// Words shown as the person's came in through the speakers. Hiding those
    /// lines brings the stats back.
    CopiedLines,
    /// The same, but hiding what can be hidden wouldn't bring them back.
    CopiesWithoutShare,
}

#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CallStats {
    /// Null until there are enough calls.
    pub usual: Option<UsualShare>,
    /// How many calls `usual` covers, or would.
    pub usual_calls: u32,
    /// The recordings of the last four weeks that have a share, or will once their
    /// copied lines are hidden. Newest first.
    pub calls: Vec<StatsCall>,
}

/// From 0 to 1.
#[derive(Clone, Debug, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct UsualShare {
    pub low: f64,
    pub high: f64,
}

#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StatsCall {
    pub id: String,
    /// Null until its copied lines are hidden.
    pub share: Option<f64>,
}

impl From<(f64, f64)> for UsualShare {
    fn from((low, high): (f64, f64)) -> Self {
        UsualShare { low, high }
    }
}

impl From<conversation::Without> for WithoutStats {
    fn from(why: conversation::Without) -> Self {
        use conversation::Without as W;
        match why {
            W::NotRecorded => WithoutStats::NotRecorded,
            W::NothingSaid => WithoutStats::NothingSaid,
            W::OneTrack => WithoutStats::OneTrack,
            W::OnlyYou => WithoutStats::OnlyYou,
            W::OnlyOthers => WithoutStats::OnlyOthers,
            W::NoneFromYou => WithoutStats::NoneFromYou,
            W::NoneFromOthers => WithoutStats::NoneFromOthers,
            W::Short => WithoutStats::Short,
            W::LittleSpeech => WithoutStats::LittleSpeech,
            W::CopiedLines => WithoutStats::CopiedLines,
            W::CopiesWithoutShare => WithoutStats::CopiesWithoutShare,
        }
    }
}

impl From<conversation::Calls> for CallStats {
    fn from(c: conversation::Calls) -> Self {
        CallStats {
            usual: c.usual.range.map(Into::into),
            usual_calls: c.usual.calls,
            calls: c
                .calls
                .into_iter()
                .map(|c| StatsCall {
                    id: c.id,
                    share: c.share,
                })
                .collect(),
        }
    }
}

/// The error is a string, as `db_select`'s is: the frontend retries by it.
fn read<T>(
    db: &DbService,
    f: impl FnOnce(&Connection) -> yapstack_library::Result<T>,
) -> Result<T, String> {
    db.read(f)
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

fn personal(db: &DbService) -> Result<PersonalStats, String> {
    read(db, |conn| stats::stats(conn, &chrono::Local::now())).map(Into::into)
}

fn session(db: &DbService, id: &str) -> Result<SessionStats, String> {
    read(db, |conn| {
        Ok(match conversation::session_share(conn, id)? {
            Ok(share) => SessionStats::Share {
                share,
                usual: conversation::usual_in_others(conn, &chrono::Local::now(), id)?
                    .range
                    .map(Into::into),
            },
            Err(why) => SessionStats::Without { reason: why.into() },
        })
    })
}

fn calls(db: &DbService) -> Result<CallStats, String> {
    read(db, |conn| conversation::calls(conn, &chrono::Local::now())).map(Into::into)
}

async fn run<T: Send + 'static>(
    service: State<'_, DbServiceState>,
    f: impl FnOnce(&DbService) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let db = service.inner().clone();
    tokio::task::spawn_blocking(move || f(&db))
        .await
        .map_err(|e| e.to_string())?
        .inspect_err(|e| tracing::warn!("stats failed: {e}"))
}

/// How much the person dictated and recorded in the last four weeks. Read-only.
#[tauri::command]
#[specta::specta]
pub async fn get_personal_stats(
    service: State<'_, DbServiceState>,
) -> Result<PersonalStats, String> {
    run(service, personal).await
}

/// How much of a finished recording was the person's own speech. Read-only.
#[tauri::command]
#[specta::specta]
pub async fn get_session_stats(
    service: State<'_, DbServiceState>,
    session_id: String,
) -> Result<SessionStats, String> {
    run(service, move |db| session(db, &session_id)).await
}

/// The person's share of their recent calls, and what it usually is. Read-only.
/// Apart from `get_personal_stats` because it reads transcripts and takes longer.
#[tauri::command]
#[specta::specta]
pub async fn get_call_stats(service: State<'_, DbServiceState>) -> Result<CallStats, String> {
    run(service, calls).await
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
        let stats = serde_json::to_value(personal(&db).unwrap()).unwrap();
        assert_eq!(stats["thisWeek"]["words"], 3);
        assert_eq!(
            stats["days"].as_array().unwrap().last().unwrap()["level"],
            3
        );
        assert_eq!(stats["pace"]["wordsPerMinute"], serde_json::Value::Null);
        assert_eq!(stats["recordings"][0]["seconds"], 90.0);
    }

    #[test]
    fn a_session_without_stats_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let db = DbService::open(&dir.path().join("yapstack.db")).unwrap();
        db.execute(
            "INSERT INTO sessions (id, title, source, status, duration_seconds) \
             VALUES ('s', 'Monday', 'MicOnly', 'completed', 900)",
            &[],
        )
        .unwrap();
        db.execute(
            "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
             chunk_duration_seconds) VALUES ('a', 's', 'Mic', 'the budget', 0, 5)",
            &[],
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(session(&db, "s").unwrap()).unwrap(),
            serde_json::json!({ "kind": "without", "reason": "onlyYou" })
        );
        let calls = calls(&db).unwrap();
        assert_eq!((calls.usual_calls, calls.calls.len()), (0, 0));
        assert!(calls.usual.is_none());
    }
}
