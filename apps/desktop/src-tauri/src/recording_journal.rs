//! Words-free recording journal: one plain timeline per recording, for support.
//!
//! Each event is one `tracing` line on the `recording_journal` target, so it
//! lands in the rotating daily log file next to everything else and shares its
//! retention. The line body is JSON: the session id, the time since the
//! recording started, and a typed event. The event type has no field that can
//! hold transcript text, which is what keeps the journal safe to share. The
//! frontend turns each event into a phrase.

use std::io::BufRead as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::commands::audio::CaptureSourceDto;
use crate::commands::live_transcription::{AudioExportFormatDto, AudioSourceLabel};

pub const TARGET: &str = "recording_journal";

/// How the file layer prints the target before the message.
const LINE_MARKER: &str = " recording_journal: ";

/// Prefix of the rotating log files written by `logging::init`.
const LOG_FILE_PREFIX: &str = "yapstack.log";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Requested,
    DeviceLost,
    EngineFailed,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecordingJournalEvent {
    Started {
        source: CaptureSourceDto,
        /// 0 for a new recording, N when resuming onto part N.
        part_index: u32,
    },
    RewindSaved {
        seconds: f32,
    },
    DeviceSwitched {
        input: AudioSourceLabel,
        device: Option<String>,
    },
    /// A device change ended on the device already in use.
    DeviceKept {
        input: AudioSourceLabel,
        device: Option<String>,
    },
    /// The stream stalled and was restarted on the same device.
    StreamRestarted {
        input: AudioSourceLabel,
        attempt: u32,
    },
    RestartFailed {
        input: AudioSourceLabel,
        attempt: u32,
        gave_up: bool,
    },
    /// The first live chunk that left captured audio waiting behind it.
    FellBehind {
        seconds: f32,
    },
    ChunkFailed,
    Stopped {
        reason: StopReason,
    },
    AudioSaved {
        format: AudioExportFormatDto,
        seconds: f32,
        encode_ms: u64,
    },
    AudioSaveFailed,
    NoAudio,
    /// Found at launch: the app ended while this recording was running.
    Interrupted,
}

#[derive(Serialize)]
struct JournalLine<'a> {
    session: &'a str,
    elapsed_ms: Option<u64>,
    event: &'a RecordingJournalEvent,
}

#[derive(Deserialize)]
struct ParsedLine {
    session: String,
    elapsed_ms: Option<u64>,
    event: RecordingJournalEvent,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct RecordingJournalEntry {
    pub ts_ms: i64,
    pub session_id: String,
    /// Time since the recording started. `None` for events written outside
    /// the recording, such as `Interrupted`.
    pub elapsed_ms: Option<u64>,
    pub event: RecordingJournalEvent,
}

pub fn record(session_id: &str, elapsed: Option<Duration>, event: RecordingJournalEvent) {
    let line = JournalLine {
        session: session_id,
        elapsed_ms: elapsed.map(|d| d.as_millis() as u64),
        event: &event,
    };
    if let Ok(json) = serde_json::to_string(&line) {
        tracing::info!(target: TARGET, "{json}");
    }
}

/// Every journal entry in the log files under `log_dir`, oldest first.
pub fn read(log_dir: &Path) -> Vec<RecordingJournalEntry> {
    let Ok(dir) = std::fs::read_dir(log_dir) else {
        return Vec::new();
    };
    // Daily files are suffixed `.YYYY-MM-DD`, so name order is date order.
    let mut files: Vec<PathBuf> = dir
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(LOG_FILE_PREFIX))
        })
        .map(|e| e.path())
        .collect();
    files.sort();

    let mut entries = Vec::new();
    for path in files {
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        for line in std::io::BufReader::new(file)
            .split(b'\n')
            .map_while(Result::ok)
        {
            if let Some(entry) = parse_line(&String::from_utf8_lossy(&line)) {
                entries.push(entry);
            }
        }
    }
    entries
}

/// Parse one file-layer line: `<rfc3339 timestamp>  INFO recording_journal: <json>`.
fn parse_line(line: &str) -> Option<RecordingJournalEntry> {
    let (head, json) = line.split_once(LINE_MARKER)?;
    let ts = head.split_whitespace().next()?;
    let ts_ms = chrono::DateTime::parse_from_rfc3339(ts)
        .ok()?
        .timestamp_millis();
    let parsed: ParsedLine = serde_json::from_str(json.trim_end()).ok()?;
    Some(RecordingJournalEntry {
        ts_ms,
        session_id: parsed.session,
        elapsed_ms: parsed.elapsed_ms,
        event: parsed.event,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::sync::{Arc, Mutex};

    /// Shared in-memory sink for a `fmt` layer configured like the file layer.
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Capture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Run `f` under a subscriber that formats exactly like the log file and
    /// return what it wrote.
    fn capture_log(f: impl FnOnce()) -> String {
        use tracing_subscriber::layer::SubscriberExt as _;
        let sink = Capture::default();
        let writer = sink.clone();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_writer(move || writer.clone())
                .with_ansi(false)
                .with_target(true),
        );
        tracing::subscriber::with_default(subscriber, f);
        let bytes = sink.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    /// The transcript the fixture session "spoke". None of it may reach the
    /// journal.
    const FIXTURE_TRANSCRIPT: &str = "Quarterly planning starts with the Henderson \
        renewal, then Priya walks through hiring for Lisbon and the budget numbers \
        we promised finance by Thursday.";

    fn fixture_session_events() -> Vec<RecordingJournalEvent> {
        use RecordingJournalEvent::*;
        vec![
            Started {
                source: CaptureSourceDto::Mixed,
                part_index: 0,
            },
            RewindSaved { seconds: 30.0 },
            DeviceSwitched {
                input: AudioSourceLabel::Mic,
                device: Some("MacBook Pro Microphone".into()),
            },
            DeviceKept {
                input: AudioSourceLabel::System,
                device: Some("MacBook Pro Speakers".into()),
            },
            StreamRestarted {
                input: AudioSourceLabel::Mic,
                attempt: 1,
            },
            RestartFailed {
                input: AudioSourceLabel::System,
                attempt: 2,
                gave_up: false,
            },
            FellBehind { seconds: 3.5 },
            ChunkFailed,
            Stopped {
                reason: StopReason::Requested,
            },
            AudioSaved {
                format: AudioExportFormatDto::Mp3,
                seconds: 1834.2,
                encode_ms: 2210,
            },
            AudioSaveFailed,
            NoAudio,
            Interrupted,
        ]
    }

    #[test]
    fn fixture_session_journal_holds_no_transcript_words() {
        let log = capture_log(|| {
            for (i, event) in fixture_session_events().into_iter().enumerate() {
                record(
                    "fixture-session",
                    Some(Duration::from_secs(i as u64 * 60)),
                    event,
                );
            }
        });

        let lowered = log.to_lowercase();
        for word in FIXTURE_TRANSCRIPT
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 3)
        {
            assert!(
                !lowered.contains(&word.to_lowercase()),
                "journal leaked transcript word {word:?}:\n{log}"
            );
        }

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("yapstack.log.2026-12-03"), &log).unwrap();
        let entries = read(dir.path());
        assert_eq!(entries.len(), fixture_session_events().len(), "{log}");
        assert!(entries.iter().all(|e| e.session_id == "fixture-session"));
        assert_eq!(entries[1].elapsed_ms, Some(60_000));
    }

    #[test]
    fn read_orders_files_by_date_and_skips_other_lines() {
        let dir = tempfile::tempdir().unwrap();
        let started = capture_log(|| {
            record(
                "a",
                Some(Duration::ZERO),
                RecordingJournalEvent::Started {
                    source: CaptureSourceDto::MicOnly,
                    part_index: 0,
                },
            )
        });
        let interrupted = capture_log(|| {
            tracing::info!(target: "yapstack_desktop", "unrelated line");
            record("a", None, RecordingJournalEvent::Interrupted);
        });
        let mut newer = std::fs::File::create(dir.path().join("yapstack.log.2026-12-04")).unwrap();
        newer.write_all(interrupted.as_bytes()).unwrap();
        std::fs::write(dir.path().join("yapstack.log.2026-12-03"), started).unwrap();
        std::fs::write(dir.path().join("other.log"), "ignored").unwrap();

        let entries = read(dir.path());
        assert_eq!(entries.len(), 2);
        assert!(matches!(
            entries[0].event,
            RecordingJournalEvent::Started { .. }
        ));
        assert!(matches!(
            entries[1].event,
            RecordingJournalEvent::Interrupted
        ));
        assert_eq!(entries[1].elapsed_ms, None);
    }
}
