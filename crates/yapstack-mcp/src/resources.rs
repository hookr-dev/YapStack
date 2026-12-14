//! `yapstack://` resources: the library as Markdown documents, and the
//! skill. The URIs match the app's deep-link identity, so an id an agent
//! reads is the id the app opens. Each document is capped and ends by naming
//! the tool to continue with.

use chrono::{Local, NaiveDate};
use rmcp::model::{Resource, ResourceTemplate};
use yapstack_library::{
    DictationQuery, Error, Library, NotesQuery, SessionQuery, SessionType, TranscriptQuery, View,
    Window,
};

const RESOURCE_CHARS: usize = 50_000;
const DICTATIONS_PAGE: u32 = 50;

/// The skill, served as resources: an entry file and two references read
/// on demand.
const SKILL: [(&str, &str, &str); 3] = [
    (
        "SKILL.md",
        "How to read this YapStack library: what's in it, how to work, what's never there.",
        include_str!("../skill/SKILL.md"),
    ),
    (
        "recipes.md",
        "Step-by-step recipes: recap a day, summarize a meeting, find who said what.",
        include_str!("../skill/recipes.md"),
    ),
    (
        "paging.md",
        "Time windows, page sizes, cursors and search widening.",
        include_str!("../skill/paging.md"),
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResourceUri {
    Today,
    Day(NaiveDate),
    LatestSession,
    Session(String),
    RecentDictations,
    Skill(usize),
}

impl ResourceUri {
    pub fn parse(uri: &str) -> Option<ResourceUri> {
        let path = uri.strip_prefix("yapstack://")?;
        Some(match path {
            "today" => ResourceUri::Today,
            "session/latest" => ResourceUri::LatestSession,
            "dictations/recent" => ResourceUri::RecentDictations,
            _ => {
                if let Some(date) = path.strip_prefix("day/") {
                    ResourceUri::Day(NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?)
                } else if let Some(id) = path.strip_prefix("session/") {
                    if id.is_empty() || id.contains('/') {
                        return None;
                    }
                    ResourceUri::Session(id.to_owned())
                } else {
                    let file = path.strip_prefix("skill/")?;
                    ResourceUri::Skill(SKILL.iter().position(|(name, ..)| *name == file)?)
                }
            }
        })
    }

    /// What the activity log names this read, without ids.
    pub fn label(&self) -> &'static str {
        match self {
            ResourceUri::Today => "today",
            ResourceUri::Day(_) => "day",
            ResourceUri::LatestSession => "session/latest",
            ResourceUri::Session(_) => "session",
            ResourceUri::RecentDictations => "dictations/recent",
            ResourceUri::Skill(_) => "skill",
        }
    }

    fn visible(&self, view: &View) -> bool {
        match self {
            ResourceUri::Today | ResourceUri::Day(_) | ResourceUri::Skill(_) => true,
            ResourceUri::LatestSession | ResourceUri::Session(_) => view.sessions_visible(),
            ResourceUri::RecentDictations => view.dictations,
        }
    }
}

fn markdown_resource(uri: &str, name: &str, about: &str) -> Resource {
    Resource::new(uri, name)
        .with_description(about)
        .with_mime_type("text/markdown")
}

pub fn listed(view: &View) -> Vec<Resource> {
    let mut out = vec![markdown_resource(
        "yapstack://today",
        "Today",
        "Today's sessions and dictations.",
    )];
    if view.sessions_visible() {
        out.push(markdown_resource(
            "yapstack://session/latest",
            "Latest session",
            "The newest session: title, notes, then the transcript's first page.",
        ));
    }
    if view.dictations {
        out.push(markdown_resource(
            "yapstack://dictations/recent",
            "Recent dictations",
            "The latest dictations.",
        ));
    }
    out.extend(SKILL.iter().map(|(file, about, _)| {
        markdown_resource(&format!("yapstack://skill/{file}"), file, about)
    }));
    out
}

pub fn templates(view: &View) -> Vec<ResourceTemplate> {
    let mut out = vec![ResourceTemplate::new("yapstack://day/{date}", "Day")
        .with_description("One day's sessions and dictations; date is YYYY-MM-DD.")
        .with_mime_type("text/markdown")];
    if view.sessions_visible() {
        out.push(
            ResourceTemplate::new("yapstack://session/{id}", "Session")
                .with_description("A session's title, notes, then the transcript's first page.")
                .with_mime_type("text/markdown"),
        );
    }
    out
}

/// A rendered resource and the library ids it holds.
pub struct Read {
    pub text: String,
    pub ids: Vec<String>,
}

/// Renders a resource. Blocking: call from a blocking thread.
pub fn read(lib: &Library, view: &View, uri: &ResourceUri) -> Result<Read, Error> {
    if !uri.visible(view) {
        return Err(Error::NotFound(
            "This connection can't read that resource.".into(),
        ));
    }
    let (text, ids, more) = match uri {
        ResourceUri::Skill(i) => (SKILL[*i].2.to_owned(), Vec::new(), ""),
        ResourceUri::Today => {
            let (text, ids) = day(lib, view, "today")?;
            (
                text,
                ids,
                "Continue with list_sessions and list_dictations.",
            )
        }
        ResourceUri::Day(date) => {
            let (text, ids) = day(lib, view, &date.to_string())?;
            (
                text,
                ids,
                "Continue with list_sessions and list_dictations.",
            )
        }
        ResourceUri::LatestSession => {
            let newest = lib.list_sessions(
                view,
                &SessionQuery {
                    limit: Some(1),
                    ..Default::default()
                },
            )?;
            match newest.items.first() {
                Some(card) => {
                    let text = session(lib, view, &card.id)?;
                    (
                        text,
                        vec![card.id.clone()],
                        "Continue with get_transcript and get_notes.",
                    )
                }
                None => (
                    "No sessions in this connection's view yet.".to_owned(),
                    Vec::new(),
                    "",
                ),
            }
        }
        ResourceUri::Session(id) => (
            session(lib, view, id)?,
            vec![id.clone()],
            "Continue with get_transcript and get_notes.",
        ),
        ResourceUri::RecentDictations => {
            let page = lib.dictations(
                view,
                &DictationQuery {
                    limit: Some(DICTATIONS_PAGE),
                    ..Default::default()
                },
            )?;
            let mut text = String::from("# Recent dictations\n");
            dictation_lines(&mut text, &page.items);
            if page.more {
                text.push_str("\nOlder dictations: call list_dictations with the cursor ");
                text.push_str(&format!("\"{}\".\n", page.next_cursor.unwrap_or_default()));
            }
            let ids = page.items.into_iter().map(|d| d.id).collect();
            (text, ids, "Continue with list_dictations.")
        }
    };
    Ok(Read {
        text: cap(text, more),
        ids,
    })
}

fn cap(text: String, continue_with: &str) -> String {
    if text.chars().count() <= RESOURCE_CHARS {
        return text;
    }
    let note = format!("\n\n… cut at {RESOURCE_CHARS} characters. {continue_with}");
    let keep = RESOURCE_CHARS - note.chars().count();
    let mut out: String = text.chars().take(keep).collect();
    out.push_str(&note);
    out
}

/// The hh:mm of a local ISO time.
fn clock(iso: &str) -> &str {
    iso.get(11..16).unwrap_or(iso)
}

fn duration(seconds: Option<f64>) -> String {
    match seconds.map(|s| (s / 60.0).round() as u64) {
        None => String::new(),
        Some(m) if m >= 60 => format!(" · {} h {} min", m / 60, m % 60),
        Some(m) => format!(" · {m} min"),
    }
}

fn day(lib: &Library, view: &View, when: &str) -> Result<(String, Vec<String>), Error> {
    let window = Window::when(when, &Local::now())?;
    let mut text = format!("# {}\n", window.described);
    let mut ids = Vec::new();
    if view.sessions_visible() {
        let page = lib.list_sessions(
            view,
            &SessionQuery {
                window: Some(window.clone()),
                order: yapstack_library::Order::Oldest,
                limit: Some(100),
                ..Default::default()
            },
        )?;
        text.push_str("\n## Sessions\n\n");
        if page.items.is_empty() {
            text.push_str("No sessions in this window.\n");
        }
        for card in &page.items {
            let kind = match card.session_type {
                SessionType::Recorded => "",
                SessionType::NoteOnly => " · notes only",
            };
            text.push_str(&format!(
                "- **{}** · {}{}{kind} · `{}`",
                card.title,
                clock(&card.start),
                duration(card.duration_seconds),
                card.id
            ));
            if let Some(preview) = &card.preview {
                text.push_str(&format!("\n  {preview}"));
            }
            text.push('\n');
            ids.push(card.id.clone());
        }
        if page.more {
            text.push_str(&format!(
                "\nMore sessions: call list_sessions with when \"{when}\", order oldest and cursor \"{}\".\n",
                page.next_cursor.unwrap_or_default()
            ));
        }
    }
    if view.dictations {
        let page = lib.dictations(
            view,
            &DictationQuery {
                window: Some(window),
                order: yapstack_library::Order::Oldest,
                limit: Some(DICTATIONS_PAGE),
                ..Default::default()
            },
        )?;
        text.push_str("\n## Dictations\n");
        if page.items.is_empty() {
            text.push_str("\nNo dictations in this window.\n");
        }
        dictation_lines(&mut text, &page.items);
        if page.more {
            text.push_str(&format!(
                "\nMore dictations: call list_dictations with when \"{when}\", order oldest and cursor \"{}\".\n",
                page.next_cursor.unwrap_or_default()
            ));
        }
        ids.extend(page.items.into_iter().map(|d| d.id));
    }
    Ok((text, ids))
}

fn dictation_lines(text: &mut String, items: &[yapstack_library::Dictation]) {
    for d in items {
        let action = serde_json::to_value(d.action).expect("serializable");
        text.push_str(&format!(
            "\n- {} · {} · {} · `{}`\n  {}\n",
            clock(&d.when),
            d.slot,
            action.as_str().unwrap_or_default(),
            d.id,
            d.text.trim()
        ));
        if let Some(heard) = &d.heard {
            text.push_str(&format!("  Heard as: {}\n", heard.trim()));
        }
    }
}

fn session(lib: &Library, view: &View, id: &str) -> Result<String, Error> {
    let transcript = if view.transcripts {
        Some(lib.transcript(
            view,
            &TranscriptQuery {
                session_id: id.to_owned(),
                ..Default::default()
            },
        )?)
    } else {
        None
    };
    let note = if view.notes {
        lib.notes(
            view,
            &NotesQuery {
                session_ids: vec![id.to_owned()],
                ..Default::default()
            },
        )?
        .notes
        .into_iter()
        .next()
    } else {
        None
    };
    let (title, start, seconds) = match (&transcript, &note) {
        (Some(t), _) => (t.title.clone(), t.start.clone(), t.duration_seconds),
        (None, Some(n)) => (n.title.clone(), String::new(), None),
        (None, None) => {
            return Err(Error::NotFound(format!(
                "No session \"{id}\" with notes in this connection's view."
            )))
        }
    };
    let mut text = format!("# {title}\n\n");
    if !start.is_empty() {
        text.push_str(&format!("{}{}", start, duration(seconds)));
    }
    text.push_str(&format!(" · `{id}`\n"));
    if let Some(note) = note {
        text.push_str("\n## Notes\n\n");
        text.push_str(&note.markdown);
        text.push('\n');
        if note.truncated {
            text.push_str(&format!(
                "\nThe notes continue: call get_notes with offset {}.\n",
                note.next_offset.unwrap_or_default()
            ));
        }
    }
    if let Some(t) = transcript {
        if !t.turns.is_empty() {
            text.push_str("\n## Transcript\n");
            for turn in &t.turns {
                text.push_str(&format!(
                    "\n**{}** · {} · [seg:{}]\n{}\n",
                    turn.speaker, turn.at, turn.seg, turn.text
                ));
            }
        }
        if let Some(cursor) = t.next_cursor {
            text.push_str(&format!(
                "\nThe transcript continues: call get_transcript with session_id \"{id}\" and cursor \"{cursor}\".\n"
            ));
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapstack_library::fixture::Fixture;

    #[test]
    fn uris_parse_and_refuse_strangers() {
        assert_eq!(
            ResourceUri::parse("yapstack://today"),
            Some(ResourceUri::Today)
        );
        assert_eq!(
            ResourceUri::parse("yapstack://session/abc-1"),
            Some(ResourceUri::Session("abc-1".into()))
        );
        assert_eq!(
            ResourceUri::parse("yapstack://day/2026-12-02"),
            Some(ResourceUri::Day(
                NaiveDate::from_ymd_opt(2026, 12, 2).unwrap()
            ))
        );
        assert_eq!(
            ResourceUri::parse("yapstack://skill/SKILL.md"),
            Some(ResourceUri::Skill(0))
        );
        for bad in [
            "yapstack://day/yesterday",
            "yapstack://session/",
            "yapstack://session/a/b",
            "yapstack://skill/secret.md",
            "file:///etc/passwd",
            "yapstack://chats",
        ] {
            assert_eq!(ResourceUri::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn lists_follow_the_view() {
        let names = |view: &View| -> Vec<String> {
            listed(view).into_iter().map(|r| r.uri.clone()).collect()
        };
        assert!(names(&View::default()).contains(&"yapstack://dictations/recent".to_owned()));
        let no_dictations = View {
            dictations: false,
            ..View::default()
        };
        assert!(!names(&no_dictations).contains(&"yapstack://dictations/recent".to_owned()));
        let dictations_only = View {
            transcripts: false,
            notes: false,
            ..View::default()
        };
        assert!(!names(&dictations_only).contains(&"yapstack://session/latest".to_owned()));
        assert_eq!(templates(&dictations_only).len(), 1);
    }

    #[test]
    fn a_session_reads_as_title_notes_then_transcript() {
        let fx = Fixture::new();
        fx.recorded("design", "Design review", "2026-12-02 09:00:00", 3900.0);
        fx.segment("design", "s1", "Mic", None, 0.0, "We ship JSON.");
        fx.segment("design", "s2", "System", None, 5.0, "Agreed.");
        fx.note("design", "<p>Decided: <strong>JSON</strong></p>");
        let read = read(
            &fx.library(),
            &View::default(),
            &ResourceUri::Session("design".into()),
        )
        .unwrap();
        let notes = read.text.find("## Notes").unwrap();
        let transcript = read.text.find("## Transcript").unwrap();
        assert!(read.text.starts_with("# Design review\n"), "{}", read.text);
        assert!(read.text.contains("1 h 5 min"), "{}", read.text);
        assert!(notes < transcript);
        assert!(
            read.text
                .contains("**Me** · 0:00 · [seg:s1]\nWe ship JSON."),
            "{}",
            read.text
        );
        assert!(
            read.text.contains("**Them** · 0:05 · [seg:s2]"),
            "{}",
            read.text
        );
        assert_eq!(read.ids, ["design"]);
    }

    #[test]
    fn hidden_items_stay_hidden() {
        let fx = Fixture::new();
        fx.folder("p", "Personal", None);
        fx.recorded("doc", "Doctor", "2026-12-02 09:00:00", 60.0);
        fx.segment("doc", "x", "Mic", None, 0.0, "private");
        fx.file("doc", "p");
        fx.dictation(
            "pasted",
            "paste",
            "2026-12-02 10:00:00",
            "Sent to Sam",
            "sent to sam",
        );
        fx.dictation(
            "deleted-note",
            "new-note",
            "2026-12-02 11:00:00",
            "Call the clinic",
            "call the clinic",
        );
        let view = View {
            hidden_folders: vec!["p".into()],
            ..View::default()
        };
        let lib = fx.library();
        assert!(matches!(
            read(&lib, &view, &ResourceUri::Session("doc".into())),
            Err(Error::NotFound(_))
        ));
        let latest = read(&lib, &view, &ResourceUri::LatestSession).unwrap();
        assert!(!latest.text.contains("Doctor"), "{}", latest.text);
        let day = read(
            &lib,
            &view,
            &ResourceUri::Day(NaiveDate::from_ymd_opt(2026, 12, 2).unwrap()),
        )
        .unwrap();
        assert!(
            ["Doctor", "Sam", "clinic"]
                .iter()
                .all(|w| !day.text.contains(w)),
            "{}",
            day.text
        );
        let recent = read(&lib, &view, &ResourceUri::RecentDictations).unwrap();
        assert!(
            !recent.text.contains("Sam") && !recent.text.contains("clinic"),
            "{}",
            recent.text
        );
    }

    #[test]
    fn long_documents_are_capped_with_a_way_on() {
        let text = cap(
            "x".repeat(RESOURCE_CHARS + 10),
            "Continue with get_transcript.",
        );
        assert_eq!(text.chars().count(), RESOURCE_CHARS);
        assert!(text.ends_with("Continue with get_transcript."));
    }
}
