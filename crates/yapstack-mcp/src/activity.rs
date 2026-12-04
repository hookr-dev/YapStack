//! The activity log: one line per request, with no query text and no
//! library content (OD8). The app shows it and trims it.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use serde::Serialize;
use yapstack_library::agents::ACTIVITY_FILE;

/// What was asked for, by name only: `{"tool": "search_library"}`,
/// `{"prompt": "recap-day"}` or `{"resource": "session"}`.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Request<'a> {
    Tool(&'a str),
    Prompt(&'a str),
    Resource(&'a str),
}

#[derive(Serialize)]
pub struct Line<'a> {
    pub client: &'a str,
    #[serde(flatten)]
    pub request: Request<'a>,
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
