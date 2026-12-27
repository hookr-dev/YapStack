//! Finding and hiding microphone lines that repeat the system audio, one session
//! at a time (ADR 0016). `yapstack_duplicates` decides which lines; this reads and
//! marks them. Text and audio are never changed.
//!
//! The three functions take a session and nothing from the UI, so a repair of the
//! whole library can call them for each session.

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde_json::json;
use specta::Type;
use tauri::State;
use yapstack_duplicates::{match_lines, Line, Settings, Verdict};

use crate::db_service::{DbService, DbServiceState};

/// Starts `segments.auto_hidden_by` for a line hidden as a duplicate; the id of
/// the run follows.
const REASON: &str = "duplicate:";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateLines {
    /// The segments that can be hidden, in time order.
    pub copies: Vec<String>,
    /// Whether there are enough of them to offer it.
    pub offered: bool,
    /// How many more lines are partly copied. They are never hidden.
    pub partly_copied: u32,
    pub hidden: Vec<HiddenRun>,
}

/// The lines one run hid that are still hidden because of it.
#[derive(Clone, Debug, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HiddenRun {
    pub run: String,
    pub lines: u32,
}

struct MicLine {
    id: String,
    text: String,
    start: f64,
    duration: f64,
    /// Edited, shown again by the user, or already hidden.
    settled: bool,
}

fn read(conn: &Connection, session_id: &str) -> rusqlite::Result<DuplicateLines> {
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM sessions WHERE id = ?1",
            [session_id],
            |r| r.get(0),
        )
        .optional()?;
    // Still recording, here or on another device: its lines are still arriving.
    if status.as_deref() != Some("completed") {
        return Ok(DuplicateLines::default());
    }

    // What was heard, not what an edit made of it.
    let system: Vec<(String, f64, f64)> = conn
        .prepare_cached(
            "SELECT COALESCE(original_text, text), audio_offset_seconds, chunk_duration_seconds \
             FROM segments WHERE session_id = ?1 AND source = 'System' \
             AND deleted_at IS NULL AND hidden = 0 AND auto_hidden_by IS NULL",
        )?
        .query_map([session_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mic: Vec<MicLine> = conn
        .prepare_cached(
            "SELECT id, COALESCE(original_text, text), audio_offset_seconds, \
             chunk_duration_seconds, \
             edited_at IS NOT NULL OR keep_visible IS 1 OR auto_hidden_by IS NOT NULL \
             FROM segments WHERE session_id = ?1 AND source = 'Mic' \
             AND deleted_at IS NULL AND hidden = 0 ORDER BY audio_offset_seconds, id",
        )?
        .query_map([session_id], |r| {
            Ok(MicLine {
                id: r.get(0)?,
                text: r.get(1)?,
                start: r.get(2)?,
                duration: r.get(3)?,
                settled: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut found = DuplicateLines {
        hidden: conn
            .prepare_cached(
                "SELECT auto_hidden_by, count(*) FROM segments WHERE session_id = ?1 \
                 AND deleted_at IS NULL AND hidden = 0 AND keep_visible IS NOT 1 \
                 AND substr(auto_hidden_by, 1, length(?2)) = ?2 GROUP BY 1 ORDER BY 1",
            )?
            .query_map([session_id, REASON], |r| {
                Ok(HiddenRun {
                    run: r.get(0)?,
                    lines: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?,
        ..DuplicateLines::default()
    };
    if system.is_empty() || mic.is_empty() {
        return Ok(found);
    }

    let mic_lines: Vec<Line> = mic
        .iter()
        .map(|l| Line {
            text: &l.text,
            start: l.start,
            duration: l.duration,
        })
        .collect();
    let system_lines: Vec<Line> = system
        .iter()
        .map(|(text, start, duration)| Line {
            text,
            start: *start,
            duration: *duration,
        })
        .collect();
    let settings = Settings::default();
    // Settled lines are matched too: a short line's neighbours may be among them.
    let results = match_lines(&mic_lines, &system_lines, &settings);
    let mut open = Vec::new();
    for (line, result) in mic.into_iter().zip(results) {
        if line.settled {
            continue;
        }
        open.push(result);
        match result.verdict {
            Verdict::Copy => found.copies.push(line.id),
            Verdict::Partial => found.partly_copied += 1,
            Verdict::NotCopy => {}
        }
    }
    found.offered = settings.worth_offering(&open);
    Ok(found)
}

fn find(db: &DbService, session_id: &str) -> rusqlite::Result<DuplicateLines> {
    db.read(|conn| read(conn, session_id))?
}

/// Hides those of `ids` that are still copies nobody has touched, and returns how
/// many. One statement, so all of them or none. The conditions are repeated in it
/// because an edit or a merged change can land after the check.
fn hide(db: &DbService, session_id: &str, ids: &[String]) -> rusqlite::Result<u32> {
    let mut copies = find(db, session_id)?.copies;
    copies.retain(|id| ids.contains(id));
    if copies.is_empty() {
        return Ok(0);
    }
    let run: String = db.read(|conn| {
        conn.query_row("SELECT ?1 || lower(hex(randomblob(16)))", [REASON], |r| {
            r.get(0)
        })
    })??;
    let done = db.execute(
        "UPDATE segments SET auto_hidden_by = $1 \
         WHERE id IN (SELECT value FROM json_each($2)) AND session_id = $3 \
         AND source = 'Mic' AND deleted_at IS NULL AND hidden = 0 AND edited_at IS NULL \
         AND keep_visible IS NOT 1 AND auto_hidden_by IS NULL \
         AND EXISTS (SELECT 1 FROM sessions WHERE id = $3 AND status = 'completed')",
        &[
            json!(run),
            json!(json!(copies).to_string()),
            json!(session_id),
        ],
    )?;
    Ok(done.rows_affected as u32)
}

/// Undoes `runs`. Only the app's own mark is cleared, so a line the user has
/// hidden since stays hidden.
fn show(db: &DbService, session_id: &str, runs: &[String]) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE segments SET auto_hidden_by = NULL WHERE session_id = $1 \
         AND auto_hidden_by IN (SELECT value FROM json_each($2))",
        &[json!(session_id), json!(json!(runs).to_string())],
    )?;
    Ok(())
}

/// The error is a string, as `db_select`'s is: the frontend retries both by it.
async fn run<T: Send + 'static>(
    service: State<'_, DbServiceState>,
    what: &'static str,
    f: impl FnOnce(&DbService) -> rusqlite::Result<T> + Send + 'static,
) -> Result<T, String> {
    let db = service.inner().clone();
    tokio::task::spawn_blocking(move || f(&db))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
        .inspect_err(|e| tracing::warn!("{what} duplicate lines failed: {e}"))
}

/// The session's lines that came in through the speakers, and those hidden for it.
#[tauri::command]
#[specta::specta]
pub async fn find_duplicate_lines(
    service: State<'_, DbServiceState>,
    session_id: String,
) -> Result<DuplicateLines, String> {
    run(service, "finding", move |db| find(db, &session_id)).await
}

/// Hides the given lines, leaving out any that changed since they were found.
/// Returns how many were hidden.
#[tauri::command]
#[specta::specta]
pub async fn hide_duplicate_lines(
    service: State<'_, DbServiceState>,
    session_id: String,
    ids: Vec<String>,
) -> Result<u32, String> {
    let hidden = run(service, "hiding", move |db| hide(db, &session_id, &ids)).await;
    #[cfg(feature = "sync")]
    if hidden.is_ok() {
        crate::sync::note_local_write();
    }
    hidden
}

/// Brings back what the given runs hid.
#[tauri::command]
#[specta::specta]
pub async fn show_duplicate_lines(
    service: State<'_, DbServiceState>,
    session_id: String,
    runs: Vec<String>,
) -> Result<(), String> {
    let shown = run(service, "showing", move |db| show(db, &session_id, &runs)).await;
    #[cfg(feature = "sync")]
    if shown.is_ok() {
        crate::sync::note_local_write();
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAID: [&str; 6] = [
        "we should move the launch to the second week of May",
        "that gives the support team time to prepare",
        "and the pricing page will be ready by then",
        "can you send the new plan to everyone today",
        "I will ask the design team for the pictures",
        "so let us meet again on Thursday at three",
    ];

    /// `call`: every system line heard again by the microphone (`m0`…), and one
    /// line of the user's own (`own`). `quiet`: the same without copies.
    fn library() -> (tempfile::TempDir, DbService) {
        let dir = tempfile::tempdir().unwrap();
        let db = DbService::open(&dir.path().join("yapstack.db")).unwrap();
        for id in ["call", "quiet"] {
            db.execute(
                "INSERT INTO sessions (id, title, status, total_segments) VALUES ($1, $1, 'completed', 13)",
                &[json!(id)],
            )
            .unwrap();
            for (i, text) in SAID.iter().enumerate() {
                add(
                    &db,
                    id,
                    &format!("{id}-s{i}"),
                    "System",
                    i as f64 * 5.0,
                    text,
                );
                if id == "call" {
                    add(&db, id, &format!("m{i}"), "Mic", i as f64 * 5.0 + 0.1, text);
                }
            }
            let own = "sorry I was on mute, that all sounds good to me";
            add(&db, id, &format!("{id}-own"), "Mic", 40.0, own);
        }
        (dir, db)
    }

    fn add(db: &DbService, session: &str, id: &str, source: &str, at: f64, text: &str) {
        db.execute(
            "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
             chunk_duration_seconds) VALUES ($1, $2, $3, $4, $5, 4)",
            &[
                json!(id),
                json!(session),
                json!(source),
                json!(text),
                json!(at),
            ],
        )
        .unwrap();
    }

    fn exec(db: &DbService, sql: &str) {
        db.execute(sql, &[]).unwrap();
    }

    fn visible_mic(db: &DbService) -> Vec<String> {
        db.read(|conn| {
            conn.prepare(&format!(
                "SELECT id FROM segments WHERE session_id = 'call' AND source = 'Mic' \
                 AND {} ORDER BY id",
                yapstack_schema::VISIBLE_SEGMENT
            ))
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        })
        .unwrap()
    }

    fn undo(db: &DbService) {
        let runs: Vec<String> = find(db, "call")
            .unwrap()
            .hidden
            .into_iter()
            .map(|h| h.run)
            .collect();
        show(db, "call", &runs).unwrap();
    }

    fn row(db: &DbService, id: &str) -> serde_json::Value {
        json!(db
            .select("SELECT * FROM segments WHERE id = $1", &[json!(id)])
            .unwrap())
    }

    #[test]
    fn copies_are_hidden_and_brought_back_after_a_restart() {
        let (dir, db) = library();
        let before = row(&db, "m0");
        let found = find(&db, "call").unwrap();
        assert_eq!(found.copies, ["m0", "m1", "m2", "m3", "m4", "m5"]);
        assert!(found.offered && found.hidden.is_empty());

        assert_eq!(hide(&db, "call", &found.copies).unwrap(), 6);
        assert_eq!(visible_mic(&db), ["call-own"]);
        drop(db);

        let db = DbService::open(&dir.path().join("yapstack.db")).unwrap();
        let found = find(&db, "call").unwrap();
        assert!(!found.offered && found.copies.is_empty());
        assert_eq!(found.hidden.len(), 1);
        assert_eq!(found.hidden[0].lines, 6);

        undo(&db);
        assert_eq!(visible_mic(&db).len(), 7);
        assert_eq!(row(&db, "m0"), before, "the line is as it was");
        assert!(find(&db, "call").unwrap().offered);
    }

    #[test]
    fn a_session_without_copies_offers_nothing() {
        let (_dir, db) = library();
        assert_eq!(find(&db, "quiet").unwrap(), DuplicateLines::default());
        assert_eq!(find(&db, "gone").unwrap(), DuplicateLines::default());
    }

    #[test]
    fn only_the_lines_asked_for_are_hidden_and_only_copies() {
        let (_dir, db) = library();
        let ids = ["m1", "call-own", "call-s0", "quiet-s0"].map(String::from);
        assert_eq!(hide(&db, "call", &ids).unwrap(), 1);
        assert!(!visible_mic(&db).contains(&"m1".to_string()));
        assert_eq!(visible_mic(&db).len(), 6);
    }

    #[test]
    fn a_line_the_user_hid_stays_hidden_through_an_undo() {
        let (_dir, db) = library();
        exec(&db, "UPDATE segments SET hidden = 1 WHERE id = 'm0'");
        let copies = find(&db, "call").unwrap().copies;
        assert!(!copies.contains(&"m0".to_string()));
        assert_eq!(hide(&db, "call", &copies).unwrap(), 5);
        // Hidden by the user after the repair as well.
        exec(&db, "UPDATE segments SET hidden = 1 WHERE id = 'm1'");
        assert_eq!(find(&db, "call").unwrap().hidden[0].lines, 4);
        undo(&db);
        assert_eq!(visible_mic(&db), ["call-own", "m2", "m3", "m4", "m5"]);
    }

    #[test]
    fn a_line_the_user_showed_or_edited_is_never_hidden() {
        let (_dir, db) = library();
        exec(&db, "UPDATE segments SET keep_visible = 1 WHERE id = 'm0'");
        exec(
            &db,
            "UPDATE segments SET original_text = text, text = 'mine', \
             edited_at = datetime('now') WHERE id = 'm1'",
        );
        let copies = ["m0", "m1", "m2"].map(String::from);
        assert_eq!(hide(&db, "call", &copies).unwrap(), 1);
        assert!(visible_mic(&db).contains(&"m0".to_string()));
        assert!(visible_mic(&db).contains(&"m1".to_string()));
    }

    #[test]
    fn an_edited_system_line_is_matched_by_what_was_heard() {
        let (_dir, db) = library();
        exec(
            &db,
            "UPDATE segments SET original_text = text, text = 'Launch: May 12.', \
             edited_at = datetime('now') WHERE id = 'call-s0'",
        );
        assert!(find(&db, "call")
            .unwrap()
            .copies
            .contains(&"m0".to_string()));
    }

    #[test]
    fn a_copy_stays_when_its_original_is_hidden_or_deleted() {
        let (_dir, db) = library();
        exec(&db, "UPDATE segments SET hidden = 1 WHERE id = 'call-s0'");
        exec(
            &db,
            "UPDATE segments SET deleted_at = datetime('now') WHERE id = 'call-s1'",
        );
        assert_eq!(find(&db, "call").unwrap().copies, ["m2", "m3", "m4", "m5"]);
    }

    #[test]
    fn a_session_that_is_recording_is_left_alone() {
        let (_dir, db) = library();
        let copies = find(&db, "call").unwrap().copies;
        exec(
            &db,
            "UPDATE sessions SET status = 'recording' WHERE id = 'call'",
        );
        assert_eq!(find(&db, "call").unwrap(), DuplicateLines::default());
        assert_eq!(hide(&db, "call", &copies).unwrap(), 0);
        assert_eq!(visible_mic(&db).len(), 7);
    }

    #[test]
    fn a_second_run_is_undone_on_its_own() {
        let (_dir, db) = library();
        hide(&db, "call", &["m0".into()]).unwrap();
        let first = find(&db, "call").unwrap().hidden[0].run.clone();
        hide(&db, "call", &["m1".into(), "m2".into()]).unwrap();
        show(&db, "call", &[first]).unwrap();
        assert_eq!(visible_mic(&db), ["call-own", "m0", "m3", "m4", "m5"]);
    }

    /// Search and the agent server read through `yapstack_library`; the total is
    /// how many lines were recorded, hidden or not.
    #[test]
    fn hidden_copies_leave_search_and_counts_follow() {
        use yapstack_library::{search, HitKind, SearchQuery, View};
        let (_dir, db) = library();
        exec(
            &db,
            "UPDATE segments SET deleted_at = datetime('now') WHERE source = 'System'",
        );
        let hits = |db: &DbService| {
            let query = SearchQuery {
                query: "pricing".into(),
                kinds: vec![HitKind::Transcript],
                ..SearchQuery::default()
            };
            db.read(|conn| search(conn, &View::default(), &query).unwrap().items.len())
                .unwrap()
        };
        assert_eq!(hits(&db), 1);
        exec(
            &db,
            "UPDATE segments SET auto_hidden_by = 'duplicate:x' WHERE id = 'm2'",
        );
        assert_eq!(hits(&db), 0);
        let total = db
            .select(
                "SELECT total_segments AS n FROM sessions WHERE id = 'call'",
                &[],
            )
            .unwrap();
        assert_eq!(total[0]["n"], json!(13));
        undo(&db);
        assert_eq!(hits(&db), 1);
    }
}
