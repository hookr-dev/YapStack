//! The six read-only tools: their names, descriptions and argument schemas,
//! and how each call maps onto the library.

use std::sync::Arc;

use chrono::Local;
use rmcp::handler::server::common::schema_for_type;
use rmcp::model::{JsonObject, Tool, ToolAnnotations};
use rmcp::schemars::{self, JsonSchema};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use yapstack_library::{
    time, DictationQuery, Error, HitKind, Library, NotesQuery, SearchQuery, SessionQuery,
    SessionType, SpeakerFilter, TranscriptQuery, View, Window,
};

use crate::instructions::describe_view;

/// No single response is larger than this, whatever the arguments.
const RESPONSE_CHARS: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolName {
    Status,
    ListSessions,
    SearchLibrary,
    GetTranscript,
    GetNotes,
    ListDictations,
}

impl ToolName {
    pub const ALL: [ToolName; 6] = [
        ToolName::Status,
        ToolName::ListSessions,
        ToolName::SearchLibrary,
        ToolName::GetTranscript,
        ToolName::GetNotes,
        ToolName::ListDictations,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ToolName::Status => "yapstack_status",
            ToolName::ListSessions => "list_sessions",
            ToolName::SearchLibrary => "search_library",
            ToolName::GetTranscript => "get_transcript",
            ToolName::GetNotes => "get_notes",
            ToolName::ListDictations => "list_dictations",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }

    fn description(self) -> &'static str {
        match self {
            ToolName::Status => {
                "The local date, time and time zone, whether agent access is on, what this \
                 connection can see, and how many sessions, notes and dictations that is. \
                 Numbers only, never library text."
            }
            ToolName::ListSessions => {
                "List sessions (recorded meetings and note-only sessions), newest first by \
                 default. Filter by time window, folder, tag, pinned or type. A session is in \
                 a window when it overlapped it. Each card has the id, title, local start, \
                 duration, status, folders, tags, a word count and a one-line preview."
            }
            ToolName::SearchLibrary => {
                "Find words across transcripts, notes, session titles and dictations. Any word \
                 can match; results come best first. matched says whether the session has \
                 \"all words\" or only some (\"any word\"). Put an exact phrase in double quotes to rank \
                 it first. Transcript hits give the segment id and offset to cite as [seg:ID], \
                 one per session: its best passage, with a count of others as good."
            }
            ToolName::GetTranscript => {
                "Read one session's transcript as speaker turns, each with its offset, speaker \
                 and the [seg:ID] of its first segment. Narrow it with from/to offsets \
                 (m:ss or h:mm:ss), a speaker (me, others, or a label such as \"Speaker 2\") \
                 or a text filter. About 24,000 characters per page; pass next_cursor for more."
            }
            ToolName::GetNotes => {
                "Read the notes of up to 10 sessions as Markdown, with [seg:ID] citations. \
                 Up to 20,000 characters per note and 60,000 per call; a cut note has \
                 truncated: true and a next_offset to pass as offset."
            }
            ToolName::ListDictations => {
                "List dictations, newest first by default, with their text, slot, where the \
                 text went (pasted, copied or saved as note) and when. Filter by time window \
                 or slot."
            }
        }
    }

    fn schema(self) -> Arc<JsonObject> {
        match self {
            ToolName::Status => schema_for_type::<StatusArgs>(),
            ToolName::ListSessions => schema_for_type::<ListSessionsArgs>(),
            ToolName::SearchLibrary => schema_for_type::<SearchArgs>(),
            ToolName::GetTranscript => schema_for_type::<TranscriptArgs>(),
            ToolName::GetNotes => schema_for_type::<NotesArgs>(),
            ToolName::ListDictations => schema_for_type::<DictationsArgs>(),
        }
    }

    pub fn tool(self) -> Tool {
        Tool::new(self.name(), self.description(), self.schema()).with_annotations(
            ToolAnnotations::new()
                .read_only(true)
                .destructive(false)
                .idempotent(true)
                .open_world(false),
        )
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct StatusArgs {}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum OrderArg {
    Newest,
    Oldest,
}

fn order(o: Option<OrderArg>) -> time::Order {
    match o {
        Some(OrderArg::Oldest) => time::Order::Oldest,
        _ => time::Order::Newest,
    }
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum TypeArg {
    Recorded,
    NoteOnly,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum KindArg {
    Transcripts,
    Notes,
    Titles,
    Dictations,
}

/// `when`, or `start` and `end`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ListSessionsArgs {
    /// today, yesterday, this week, last week, last N days, a weekday name, or
    /// YYYY-MM-DD, optionally followed by morning, afternoon or evening.
    when: Option<String>,
    /// ISO date or date-time; use instead of `when`.
    start: Option<String>,
    /// ISO date or date-time; a date-only end includes that day.
    end: Option<String>,
    /// Folder name or id; includes its subfolders.
    folder: Option<String>,
    /// Tag name or id.
    tag: Option<String>,
    pinned: Option<bool>,
    #[serde(rename = "type")]
    session_type: Option<TypeArg>,
    order: Option<OrderArg>,
    /// 1 to 100, default 25.
    limit: Option<u32>,
    /// next_cursor from the previous page.
    cursor: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    /// Words to find.
    query: String,
    /// Which kinds to search; default every kind this connection can see.
    kinds: Option<Vec<KindArg>>,
    when: Option<String>,
    start: Option<String>,
    end: Option<String>,
    /// Limit to sessions in this folder (name or id) and its subfolders.
    folder: Option<String>,
    /// 1 to 100, default 20.
    limit: Option<u32>,
    cursor: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct TranscriptArgs {
    session_id: String,
    /// Offset to start at: seconds, m:ss or h:mm:ss.
    from: Option<String>,
    /// Offset to stop before.
    to: Option<String>,
    /// me, others, or a label such as "Speaker 2".
    speaker: Option<String>,
    /// Keep only segments containing this text.
    query: Option<String>,
    cursor: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct NotesArgs {
    /// 1 to 10 session ids.
    session_ids: Vec<String>,
    /// Characters per note, up to 20000.
    max_chars: Option<usize>,
    /// next_offset from a previous call.
    offset: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DictationsArgs {
    when: Option<String>,
    start: Option<String>,
    end: Option<String>,
    /// Slot name or id.
    slot: Option<String>,
    order: Option<OrderArg>,
    /// 1 to 200, default 50.
    limit: Option<u32>,
    cursor: Option<String>,
}

/// A successful call: the JSON body and what the activity log records.
pub struct Outcome {
    pub text: String,
    pub ids: Vec<String>,
}

impl Outcome {
    /// Renders `body` with the local time added, refused when it would pass
    /// the hard cap.
    pub fn new(mut body: Value, ids: Vec<String>) -> Result<Outcome, Error> {
        if let Value::Object(map) = &mut body {
            map.retain(|_, v| !v.is_null());
            map.insert("now".into(), now_line().into());
        }
        let text = body.to_string();
        if text.chars().count() > RESPONSE_CHARS {
            return Err(Error::Invalid(format!(
                "The result is over {RESPONSE_CHARS} characters. Pass a smaller limit, a \
                 narrower window, or fewer session ids."
            )));
        }
        Ok(Outcome { text, ids })
    }
}

fn parse<T: DeserializeOwned>(args: Option<JsonObject>) -> Result<T, Error> {
    serde_json::from_value(Value::Object(args.unwrap_or_default()))
        .map_err(|e| Error::Invalid(format!("Invalid arguments: {e}")))
}

fn window(
    when: Option<String>,
    start: Option<String>,
    end: Option<String>,
) -> Result<Option<Window>, Error> {
    Window::from_args(
        when.as_deref(),
        start.as_deref(),
        end.as_deref(),
        &Local::now(),
    )
}

/// The local time line every response carries, so an agent can resolve
/// "Tuesday" itself.
fn now_line() -> String {
    Local::now().format("%A %Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// Runs one tool against the library. Blocking: call from a blocking thread.
pub fn run(
    tool: ToolName,
    lib: &Library,
    view: &View,
    args: Option<JsonObject>,
) -> Result<Outcome, Error> {
    let (body, ids) = match tool {
        ToolName::Status => {
            parse::<StatusArgs>(args)?;
            let counts = lib.status(view)?;
            let body = json!({
                "agent_access": "on",
                "this_connection_sees": describe_view(view),
                "library": counts,
            });
            (body, Vec::new())
        }
        ToolName::ListSessions => {
            let a: ListSessionsArgs = parse(args)?;
            let window = window(a.when, a.start, a.end)?;
            let page = lib.list_sessions(
                view,
                &SessionQuery {
                    window: window.clone(),
                    folder: a.folder,
                    tag: a.tag,
                    pinned: a.pinned,
                    session_type: a.session_type.map(|t| match t {
                        TypeArg::Recorded => SessionType::Recorded,
                        TypeArg::NoteOnly => SessionType::NoteOnly,
                    }),
                    order: order(a.order),
                    limit: a.limit,
                    cursor: a.cursor,
                },
            )?;
            let ids = page.items.iter().map(|c| c.id.clone()).collect();
            let empty = page
                .items
                .is_empty()
                .then_some("No sessions match in this connection's view for these filters.");
            (
                json!({ "window": window, "sessions": page, "empty": empty }),
                ids,
            )
        }
        ToolName::SearchLibrary => {
            let a: SearchArgs = parse(args)?;
            let window = window(a.when, a.start, a.end)?;
            let kinds = a
                .kinds
                .unwrap_or_default()
                .into_iter()
                .map(|k| match k {
                    KindArg::Transcripts => HitKind::Transcript,
                    KindArg::Notes => HitKind::Note,
                    KindArg::Titles => HitKind::Title,
                    KindArg::Dictations => HitKind::Dictation,
                })
                .collect();
            let page = lib.search(
                view,
                &SearchQuery {
                    query: a.query,
                    kinds,
                    window: window.clone(),
                    folder: a.folder,
                    limit: a.limit,
                    cursor: a.cursor,
                    ..SearchQuery::default()
                },
            )?;
            let mut ids: Vec<String> = page
                .items
                .iter()
                .filter_map(|h| h.dictation_id.clone().or_else(|| h.session_id.clone()))
                .collect();
            ids.sort();
            ids.dedup();
            let empty = page
                .items
                .is_empty()
                .then_some("Nothing matches in this connection's view.");
            (
                json!({ "window": window, "hits": page, "empty": empty }),
                ids,
            )
        }
        ToolName::GetTranscript => {
            let a: TranscriptArgs = parse(args)?;
            let page = lib.transcript(
                view,
                &TranscriptQuery {
                    session_id: a.session_id,
                    from: a.from.as_deref().map(time::parse_offset).transpose()?,
                    to: a.to.as_deref().map(time::parse_offset).transpose()?,
                    speaker: a.speaker.as_deref().map(SpeakerFilter::parse),
                    contains: a.query,
                    cursor: a.cursor,
                },
            )?;
            let ids = vec![page.session_id.clone()];
            (serde_json::to_value(page).expect("serializable"), ids)
        }
        ToolName::GetNotes => {
            let a: NotesArgs = parse(args)?;
            let page = lib.notes(
                view,
                &NotesQuery {
                    session_ids: a.session_ids,
                    max_chars: a.max_chars,
                    offset: a.offset.unwrap_or(0),
                },
            )?;
            let ids = page.notes.iter().map(|n| n.session_id.clone()).collect();
            (serde_json::to_value(page).expect("serializable"), ids)
        }
        ToolName::ListDictations => {
            let a: DictationsArgs = parse(args)?;
            let window = window(a.when, a.start, a.end)?;
            let page = lib.dictations(
                view,
                &DictationQuery {
                    window: window.clone(),
                    slot: a.slot,
                    order: order(a.order),
                    limit: a.limit,
                    cursor: a.cursor,
                },
            )?;
            let ids = page.items.iter().map(|d| d.id.clone()).collect();
            let empty = page
                .items
                .is_empty()
                .then_some("No dictations match in this connection's view.");
            (
                json!({ "window": window, "dictations": page, "empty": empty }),
                ids,
            )
        }
    };
    Outcome::new(body, ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_read_only_and_refuses_unknown_arguments() {
        for tool in ToolName::ALL {
            let t = tool.tool();
            let ann = t.annotations.as_ref().unwrap();
            assert_eq!(ann.read_only_hint, Some(true), "{}", tool.name());
            assert_eq!(ann.open_world_hint, Some(false), "{}", tool.name());
            assert_eq!(
                t.input_schema.get("additionalProperties"),
                Some(&Value::Bool(false)),
                "{}: {:?}",
                tool.name(),
                t.input_schema
            );
            assert_eq!(ToolName::from_name(tool.name()), Some(tool));
        }
    }

    #[test]
    fn unknown_arguments_name_the_valid_ones() {
        let mut args = JsonObject::new();
        args.insert("qeury".into(), "x".into());
        let err = parse::<SearchArgs>(Some(args)).err().unwrap().to_string();
        assert!(
            err.contains("unknown field `qeury`") && err.contains("`query`"),
            "{err}"
        );
    }
}
