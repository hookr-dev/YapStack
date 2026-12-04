//! The activity log: one line per tool call, with no query text and no
//! library content (OD8). The app shows it and trims it.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use serde::Serialize;
use yapstack_library::agents::ACTIVITY_FILE;

#[derive(Serialize)]
pub struct Line<'a> {
    pub client: &'a str,
    pub tool: &'a str,
    pub ok: bool,
    pub results: usize,
    pub ids: &'a [String],
}

/// Appends `line` with the current time as one write, so concurrent server
/// processes never interleave within a line.
pub fn append(app_dir: &Path, line: &Line) -> std::io::Result<()> {
    #[derive(Serialize)]
    struct Stamped<'a> {
        at: String,
        #[serde(flatten)]
        line: &'a Line<'a>,
    }
    let mut text = serde_json::to_string(&Stamped {
        at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        line,
    })?;
    text.push('\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(app_dir.join(ACTIVITY_FILE))?
        .write_all(text.as_bytes())
}
