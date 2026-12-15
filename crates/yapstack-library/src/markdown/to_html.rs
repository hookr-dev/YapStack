//! Markdown to note HTML: the inverse of [`super::note_to_markdown`], in the
//! exact shape the desktop's Tiptap editor writes, so a note saved from
//! Markdown reads on the desktop as if it had been typed there.
//!
//! Blocks: paragraphs (a line break is a hard break), headings, bullet,
//! ordered and task lists nested by two spaces, quotes, fenced code and rules.
//! Inline: `**bold**`, `*italic*`, `~~strike~~`, `==highlight==`, `` `code` ``,
//! `[label](href)` and `[seg:ID]` transcript references. Anything else is text.

/// Converts Markdown to note HTML. `segment_offset` gives a referenced
/// segment's start in seconds; a reference it can't resolve is stored as the
/// desktop's pending pill, which the desktop resolves once the segment exists.
pub fn markdown_to_note_html(
    markdown: &str,
    segment_offset: &dyn Fn(&str) -> Option<f64>,
) -> String {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out = String::new();
    blocks(&lines, segment_offset, &mut out);
    // Tiptap keeps a paragraph last, so the caret can always leave a list,
    // heading or quote; an empty note is that one paragraph.
    if !out.ends_with("</p>") || out.ends_with("</p></blockquote>") {
        out.push_str("<p></p>");
    }
    out
}

type Resolve<'a> = &'a dyn Fn(&str) -> Option<f64>;

fn blocks(lines: &[&str], seg: Resolve, out: &mut String) {
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if t.is_empty() {
            i += 1;
        } else if t.starts_with("```") {
            // The language isn't kept: `note_to_markdown` writes every fence bare.
            let end = (i + 1..lines.len())
                .find(|&j| lines[j].trim() == "```")
                .unwrap_or(lines.len());
            out.push_str("<pre><code>");
            out.push_str(&text(&lines[i + 1..end].join("\n")));
            out.push_str("</code></pre>");
            i = end + 1;
        } else if t.starts_with('>') {
            let start = i;
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                i += 1;
            }
            let inner: Vec<&str> = lines[start..i]
                .iter()
                .map(|l| {
                    let l = &l.trim_start()[1..];
                    l.strip_prefix(' ').unwrap_or(l)
                })
                .collect();
            out.push_str("<blockquote>");
            let before = out.len();
            blocks(&inner, seg, out);
            if out.len() == before {
                out.push_str("<p></p>");
            }
            out.push_str("</blockquote>");
        } else if is_rule(t) {
            out.push_str("<hr>");
            i += 1;
        } else if let Some((level, body)) = heading(t) {
            out.push_str(&format!("<h{level}>"));
            inline(body, seg, out);
            out.push_str(&format!("</h{level}>"));
            i += 1;
        } else if marker(lines[i]).is_some() {
            i = list(lines, i, seg, out);
        } else {
            let start = i;
            i += 1;
            while i < lines.len() && !lines[i].trim().is_empty() && !starts_block(lines[i]) {
                i += 1;
            }
            let body: Vec<&str> = lines[start..i].iter().map(|l| l.trim()).collect();
            out.push_str("<p>");
            inline(&body.join("\n"), seg, out);
            out.push_str("</p>");
        }
    }
}

fn starts_block(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("```")
        || t.starts_with('>')
        || is_rule(t)
        || heading(t).is_some()
        || marker(line).is_some()
}

fn is_rule(t: &str) -> bool {
    let mut chars = t.chars().filter(|c| !c.is_whitespace());
    let Some(first @ ('-' | '*' | '_')) = chars.next() else {
        return false;
    };
    let rest: Vec<char> = chars.collect();
    rest.len() >= 2 && rest.iter().all(|&c| c == first)
}

fn heading(t: &str) -> Option<(usize, &str)> {
    let level = t.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &t[level..];
    if rest.is_empty() {
        return Some((level, ""));
    }
    rest.strip_prefix(' ').map(|body| (level, body.trim()))
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Bullet,
    Ordered,
    Task,
}

struct Marker<'a> {
    depth: usize,
    kind: Kind,
    number: u32,
    checked: bool,
    body: &'a str,
}

/// What follows a list marker: nothing, or a space and the item's text.
fn after_marker(rest: &str) -> Option<&str> {
    if rest.is_empty() {
        Some("")
    } else {
        rest.strip_prefix(' ')
    }
}

/// A list item's marker: `- `, `* `, `+ `, `1. `, `1) `, or a bullet followed
/// by `[ ]` / `[x]`. Two leading spaces nest one level.
fn marker(line: &str) -> Option<Marker<'_>> {
    let indent: usize = line
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 2 } else { 1 })
        .sum();
    let s = line.trim_start();
    let (kind, number, body) = if let Some(rest) = s.strip_prefix(['-', '*', '+']) {
        (Kind::Bullet, 1, after_marker(rest)?)
    } else {
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let rest = s[digits..].strip_prefix(['.', ')'])?;
        (
            Kind::Ordered,
            s[..digits].parse().ok()?,
            after_marker(rest)?,
        )
    };
    let mut m = Marker {
        depth: indent / 2,
        kind,
        number,
        checked: false,
        body: body.trim(),
    };
    if kind == Kind::Bullet {
        for (box_, checked) in [("[ ]", false), ("[x]", true), ("[X]", true)] {
            if let Some(rest) = m.body.strip_prefix(box_) {
                if rest.is_empty() || rest.starts_with(' ') {
                    m.kind = Kind::Task;
                    m.checked = checked;
                    m.body = rest.trim();
                }
            }
        }
    }
    Some(m)
}

struct Item {
    depth: usize,
    kind: Kind,
    number: u32,
    checked: bool,
    body: String,
}

/// Reads the list starting at `lines[start]` and writes it; returns the index
/// of the first line after it. A line without a marker continues the item
/// above it after a hard break; a blank line or another block ends the list.
fn list(lines: &[&str], start: usize, seg: Resolve, out: &mut String) -> usize {
    let mut items: Vec<Item> = Vec::new();
    let mut i = start;
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            break;
        }
        if let Some(m) = marker(line) {
            items.push(Item {
                depth: m.depth,
                kind: m.kind,
                number: m.number,
                checked: m.checked,
                body: m.body.to_owned(),
            });
        } else if starts_block(line) {
            break;
        } else if let Some(last) = items.last_mut() {
            last.body.push('\n');
            last.body.push_str(line.trim());
        }
        i += 1;
    }
    write_items(&items, seg, out);
    i
}

/// Writes sibling items and their children. Items deeper than the shallowest
/// belong to the item above them; a change of kind starts a new list.
fn write_items(items: &[Item], seg: Resolve, out: &mut String) {
    let Some(base) = items.iter().map(|it| it.depth).min() else {
        return;
    };
    let mut i = 0;
    while i < items.len() {
        let kind = items[i].kind;
        match kind {
            Kind::Bullet => out.push_str("<ul>"),
            Kind::Task => out.push_str("<ul data-type=\"taskList\">"),
            Kind::Ordered if items[i].number == 1 => out.push_str("<ol>"),
            Kind::Ordered => out.push_str(&format!("<ol start=\"{}\">", items[i].number)),
        }
        while i < items.len() && items[i].kind == kind {
            let item = &items[i];
            let children_end = (i + 1..items.len())
                .find(|&j| items[j].depth <= base)
                .unwrap_or(items.len());
            let children = &items[i + 1..children_end];
            if kind == Kind::Task {
                out.push_str(&format!(
                    "<li data-checked=\"{}\" data-type=\"taskItem\"><label><input type=\"checkbox\"{}><span></span></label><div><p>",
                    item.checked,
                    if item.checked { " checked=\"checked\"" } else { "" }
                ));
            } else {
                out.push_str("<li><p>");
            }
            inline(&item.body, seg, out);
            out.push_str("</p>");
            write_items(children, seg, out);
            out.push_str(if kind == Kind::Task {
                "</div></li>"
            } else {
                "</li>"
            });
            i = children_end;
        }
        out.push_str(if kind == Kind::Ordered {
            "</ol>"
        } else {
            "</ul>"
        });
    }
}

/// Marks in the order Tiptap nests them (link outermost), which is the order
/// its serializer opens them in.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Mark {
    Link(String),
    Bold,
    Code,
    Italic,
    Strike,
    Highlight,
}

enum Leaf {
    Text(String),
    Break,
    Html(String),
}

struct Run {
    marks: Vec<Mark>,
    leaf: Leaf,
}

fn inline(s: &str, seg: Resolve, out: &mut String) {
    serialize(&parse_inline(s, seg), out);
}

/// Opens and closes marks between runs the way ProseMirror's serializer does:
/// the marks two neighbours share as a prefix stay open.
fn serialize(runs: &[Run], out: &mut String) {
    let mut open: Vec<&Mark> = Vec::new();
    for run in runs {
        let mut marks: Vec<&Mark> = run.marks.iter().collect();
        marks.sort();
        marks.dedup();
        let keep = open.iter().zip(&marks).take_while(|(a, b)| a == b).count();
        while open.len() > keep {
            out.push_str(close_tag(open.pop().unwrap()));
        }
        for m in &marks[keep..] {
            out.push_str(&open_tag(m));
            open.push(m);
        }
        match &run.leaf {
            Leaf::Text(t) => out.push_str(&text(t)),
            Leaf::Break => out.push_str("<br>"),
            Leaf::Html(h) => out.push_str(h),
        }
    }
    while let Some(m) = open.pop() {
        out.push_str(close_tag(m));
    }
}

fn open_tag(m: &Mark) -> String {
    match m {
        Mark::Link(href) => format!(
            "<a target=\"_blank\" rel=\"noopener noreferrer nofollow\" class=\"text-note-accent underline\" href=\"{}\">",
            attr(href)
        ),
        Mark::Bold => "<strong>".into(),
        Mark::Code => "<code>".into(),
        Mark::Italic => "<em>".into(),
        Mark::Strike => "<s>".into(),
        Mark::Highlight => "<mark>".into(),
    }
}

fn close_tag(m: &Mark) -> &'static str {
    match m {
        Mark::Link(_) => "</a>",
        Mark::Bold => "</strong>",
        Mark::Code => "</code>",
        Mark::Italic => "</em>",
        Mark::Strike => "</s>",
        Mark::Highlight => "</mark>",
    }
}

/// A piece of inline text before emphasis is matched: finished runs, or a
/// run of `*`, `~` or `=` that may open or close a span.
enum Node {
    Runs(Vec<Run>),
    Delim {
        c: u8,
        count: usize,
        can_open: bool,
        can_close: bool,
        marks: Vec<Mark>,
    },
}

impl Node {
    fn add(&mut self, mark: &Mark) {
        match self {
            Node::Runs(runs) => {
                for run in runs {
                    // Tiptap's code mark excludes every other mark.
                    if run.marks != [Mark::Code] {
                        run.marks.push(mark.clone());
                    }
                }
            }
            Node::Delim { marks, .. } => marks.push(mark.clone()),
        }
    }
}

/// Inline Markdown to runs: code spans, references, links and breaks first,
/// then emphasis matched over a delimiter stack as CommonMark does.
fn parse_inline(s: &str, seg: Resolve) -> Vec<Run> {
    let b = s.as_bytes();
    let mut nodes: Vec<Node> = Vec::new();
    let mut text_start = 0;
    let mut i = 0;
    let leaf = |leaf: Leaf, marks: Vec<Mark>| Node::Runs(vec![Run { marks, leaf }]);
    while i < b.len() {
        let token = match b[i] {
            b'\n' => Some((leaf(Leaf::Break, vec![]), i + 1)),
            b'`' => code_span(s, i)
                .map(|(body, end)| (leaf(Leaf::Text(body.to_owned()), vec![Mark::Code]), end)),
            b'[' => segment_ref(s, i)
                .map(|(id, end)| (leaf(Leaf::Html(pill(id, seg(id))), vec![]), end))
                .or_else(|| {
                    link(s, i).map(|(label, href, end)| {
                        let mut node = Node::Runs(parse_inline(label, seg));
                        node.add(&Mark::Link(href.to_owned()));
                        (node, end)
                    })
                }),
            c @ (b'*' | b'~' | b'=') => {
                let count = b[i..].iter().take_while(|&&x| x == c).count();
                let before = s[..i].chars().next_back();
                let after = s[i + count..].chars().next();
                let space = |ch: Option<char>| ch.is_none_or(char::is_whitespace);
                let punct = |ch: Option<char>| ch.is_some_and(|ch| ch.is_ascii_punctuation());
                let left = !space(after) && (!punct(after) || space(before) || punct(before));
                let right = !space(before) && (!punct(before) || space(after) || punct(after));
                let node = Node::Delim {
                    c,
                    count,
                    can_open: left && (c == b'*' || count >= 2),
                    can_close: right && (c == b'*' || count >= 2),
                    marks: vec![],
                };
                Some((node, i + count))
            }
            _ => None,
        };
        match token {
            Some((node, end)) => {
                if text_start < i {
                    nodes.push(leaf(Leaf::Text(s[text_start..i].to_owned()), vec![]));
                }
                nodes.push(node);
                i = end;
                text_start = end;
            }
            None => i += s[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    if text_start < b.len() {
        nodes.push(leaf(Leaf::Text(s[text_start..].to_owned()), vec![]));
    }
    match_emphasis(&mut nodes);
    let mut runs = Vec::new();
    for node in nodes {
        match node {
            Node::Runs(r) => runs.extend(r),
            Node::Delim {
                c, count, marks, ..
            } if count > 0 => runs.push(Run {
                marks,
                leaf: Leaf::Text(char::from(c).to_string().repeat(count)),
            }),
            Node::Delim { .. } => {}
        }
    }
    runs
}

/// Pairs closers with the nearest opener of the same character, innermost
/// first, and marks everything between them. Unpaired delimiters stay text.
fn match_emphasis(nodes: &mut [Node]) {
    let mut openers: Vec<usize> = Vec::new();
    // Where a failed search for an opener stopped, by (character, closer
    // length mod 3, closer can open), so no opener is scanned twice.
    let mut bottom: std::collections::HashMap<(u8, usize, bool), usize> = Default::default();
    let mut k = 0;
    while k < nodes.len() {
        let Node::Delim {
            c,
            count,
            can_open,
            can_close,
            ..
        } = nodes[k]
        else {
            k += 1;
            continue;
        };
        if count == 0 {
            k += 1;
            continue;
        }
        if can_close {
            let key = (c, count % 3, can_open);
            let floor = bottom.get(&key).copied().unwrap_or(0);
            let found = (floor..openers.len()).rev().find(|&j| {
                let Node::Delim {
                    c: oc,
                    count: on,
                    can_close: oc_close,
                    ..
                } = nodes[openers[j]]
                else {
                    return false;
                };
                // CommonMark's rule of three, so `*a**b*` pairs the outer stars.
                let three = c == b'*'
                    && (can_open || oc_close)
                    && (on + count) % 3 == 0
                    && !(on % 3 == 0 && count % 3 == 0);
                oc == c && on > 0 && !three && (c == b'*' || on >= 2)
            });
            match found {
                Some(j) => {
                    let o = openers[j];
                    let Node::Delim { count: on, .. } = nodes[o] else {
                        unreachable!()
                    };
                    let used = if on >= 2 && count >= 2 { 2 } else { 1 };
                    let mark = match (c, used) {
                        (b'*', 2) => Mark::Bold,
                        (b'*', _) => Mark::Italic,
                        (b'~', _) => Mark::Strike,
                        _ => Mark::Highlight,
                    };
                    for node in &mut nodes[o + 1..k] {
                        node.add(&mark);
                    }
                    if let Node::Delim { count, .. } = &mut nodes[o] {
                        *count -= used;
                    }
                    if let Node::Delim { count, .. } = &mut nodes[k] {
                        *count -= used;
                    }
                    // Openers between the pair can no longer close anything.
                    openers.truncate(j + usize::from(on - used > 0));
                    continue;
                }
                None => {
                    bottom.insert(key, openers.len());
                }
            }
        }
        if can_open {
            openers.push(k);
        }
        k += 1;
    }
}

/// `` `body` `` at `i`: the body and the index after the closing backtick.
fn code_span(s: &str, i: usize) -> Option<(&str, usize)> {
    let close = s[i + 1..].find(['`', '\n'])?;
    let body = &s[i + 1..i + 1 + close];
    (s[i + 1 + close..].starts_with('`') && !body.is_empty()).then_some((body, i + close + 2))
}

/// `[seg:ID]` at `i`, with an ID of no spaces.
fn segment_ref(s: &str, i: usize) -> Option<(&str, usize)> {
    let rest = s[i..].strip_prefix("[seg:")?;
    let close = rest.find(']')?;
    let id = &rest[..close];
    (!id.is_empty() && !id.contains(char::is_whitespace)).then_some((id, i + 5 + close + 1))
}

/// `[label](href)` at `i`, brackets and parentheses balanced, on one line.
fn link(s: &str, i: usize) -> Option<(&str, &str, usize)> {
    let label_end = balanced(s, i, b'[', b']')?;
    let label = &s[i + 1..label_end];
    if !s[label_end + 1..].starts_with('(') || label.is_empty() {
        return None;
    }
    let href_end = balanced(s, label_end + 1, b'(', b')')?;
    let href = s[label_end + 2..href_end].trim();
    (!href.is_empty() && !href.contains(char::is_whitespace) && allowed_href(href)).then_some((
        label,
        href,
        href_end + 1,
    ))
}

fn balanced(s: &str, open_at: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    for (j, &c) in s.as_bytes().iter().enumerate().skip(open_at) {
        match c {
            b'\n' => return None,
            c if c == open => depth += 1,
            c if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
    }
    None
}

/// The link schemes the desktop editor keeps; a link with any other scheme
/// would be dropped there, so it stays text here.
fn allowed_href(href: &str) -> bool {
    const SCHEMES: [&str; 10] = [
        "http", "https", "ftp", "ftps", "mailto", "tel", "callto", "sms", "cid", "xmpp",
    ];
    match href.find([':', '/', '?', '#']) {
        Some(j) if href.as_bytes()[j] == b':' => {
            SCHEMES.iter().any(|s| s.eq_ignore_ascii_case(&href[..j]))
        }
        _ => true,
    }
}

/// The desktop's segment pill as its editor writes it, node attributes
/// first: labelled with the segment's start when it resolves, pending (empty)
/// when it doesn't.
fn pill(id: &str, offset: Option<f64>) -> String {
    let id = attr(id);
    let (label, seconds) = match offset {
        Some(seconds) => {
            let seconds = if seconds > 0.0 { seconds } else { 0.0 };
            (clock(seconds), seconds)
        }
        None => (String::new(), 0.0),
    };
    format!(
        "<span segmentid=\"{id}\" timestamp=\"{label}\" offsetseconds=\"{seconds}\" data-segment-ref=\"\" \
         data-segment-id=\"{id}\" data-timestamp=\"{label}\" data-offset=\"{seconds}\">{label}</span>"
    )
}

/// `m:ss`, or `h:mm:ss` from an hour, as the desktop's `formatTime`.
fn clock(seconds: f64) -> String {
    let total = seconds.floor() as u64;
    let (h, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Text as the browser serializes it.
fn text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
    out
}

/// An attribute value as the browser serializes it.
fn attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::markdown::note_to_markdown;

    #[derive(serde::Deserialize)]
    struct Vector {
        name: String,
        markdown: String,
        html: String,
        segments: HashMap<String, f64>,
    }

    fn vectors() -> Vec<Vector> {
        serde_json::from_str(include_str!("../../vectors/note_markdown.json")).unwrap()
    }

    fn none(_: &str) -> Option<f64> {
        None
    }

    #[test]
    fn vectors_convert_both_ways() {
        let vectors = vectors();
        assert!(vectors.len() >= 20);
        for v in vectors {
            let html = markdown_to_note_html(&v.markdown, &|id| v.segments.get(id).copied());
            assert_eq!(html, v.html, "{}: markdown to html", v.name);
            assert_eq!(
                note_to_markdown(&v.html),
                v.markdown,
                "{}: html to markdown",
                v.name
            );
        }
    }

    /// Notes written by the desktop editor, from this crate's and the
    /// desktop's tests. Their Markdown survives a trip through HTML unchanged.
    #[test]
    fn desktop_notes_round_trip_through_markdown() {
        let notes = [
            "<h2>Decisions</h2><p>We <strong>ship</strong> the <em>JSON</em> export &amp; drop <s>CSV</s>.</p><p>Second&nbsp;para<br>next line</p>",
            r#"<p>Agreed <span data-segment-ref="" data-segment-id="seg-42" data-timestamp="12:05" data-offset="725">12:05</span> and <span data-segment-ref="" data-segment-id="seg-7" data-timestamp="" data-offset="0"></span>.</p>"#,
            r#"<p><span class="x">kept</span> <mark>hot</mark></p>"#,
            "<ul><li><p>One</p><ul><li><p>One a</p></li></ul></li><li><p>Two</p></li></ul><ol start=\"3\"><li><p>Three</p></li><li><p>Four</p></li></ol>",
            r#"<ul data-type="taskList"><li data-checked="true" data-type="taskItem"><label><input type="checkbox" checked="checked"><span></span></label><div><p>Send recap</p></div></li><li data-checked="false" data-type="taskItem"><label><input type="checkbox"><span></span></label><div><p>File ticket</p></div></li></ul>"#,
            "<blockquote><p>Quoted line</p></blockquote><pre><code class=\"language-rust\">fn main() {\n    x &lt; y\n}</code></pre><hr><p>See <a href=\"https://example.com/a?b=1&amp;c=2\">the doc</a> and <code>cargo test</code>.</p>",
            "<p>first line</p><p></p>",
            "<h2>Title</h2><p></p>",
            "<ul><li><p>one</p></li><li><p></p></li></ul>",
            r#"<ul data-type="taskList"><li data-checked="false" data-type="taskItem"><label><input type="checkbox"><span></span></label><div><p>todo</p></div></li></ul>"#,
            r#"<p>See <span data-segment-ref="" data-segment-id="seg-1" data-timestamp="1:00" data-offset="60">1:00</span></p><p></p>"#,
            r#"<p><strong>Key <span data-segment-ref="" data-segment-id="ffff0000aaaa" data-timestamp="" data-offset="0"></span></strong> point</p>"#,
            "<p><a href=\"https://example.com\">site</a> <u>word</u></p>",
        ];
        let offsets = |id: &str| match id {
            "seg-42" => Some(725.0),
            "seg-1" => Some(60.0),
            _ => None,
        };
        for html in notes {
            let md = note_to_markdown(html);
            let again = note_to_markdown(&markdown_to_note_html(&md, &offsets));
            assert_eq!(again, md, "{html}");
        }
    }

    #[test]
    fn a_saved_note_converts_to_itself() {
        for v in vectors() {
            let resolve = |id: &str| v.segments.get(id).copied();
            let html = markdown_to_note_html(&v.markdown, &resolve);
            let md = note_to_markdown(&html);
            assert_eq!(markdown_to_note_html(&md, &resolve), html, "{}", v.name);
        }
    }

    #[test]
    fn typed_markdown_settles_after_one_trip() {
        let typed = [
            "* star bullet\n+ plus bullet",
            "1) one\n1) two\n1) three",
            "#No space is text\n####### seven",
            "- [X] capital\n- [ ]",
            "-\n- \n1.",
            "line\n# heading right after\n- list right after\n> quote right after",
            "**unclosed bold and *unclosed italic",
            "**a***b* and *a **b** c*",
            "`code with **stars**` and ``",
            "[label](https://a.example/x_(y)) [seg: intro] [seg:]",
            "\t- tab indented\n    - deeper",
            "> - quoted list\n> \n> > nested quote",
            "```rust\nlet x = 1;",
            "***\n___\n* * *",
            "Windows\r\nline endings\r\n",
        ];
        for md in typed {
            let html = markdown_to_note_html(md, &none);
            let settled = note_to_markdown(&html);
            let html_again = markdown_to_note_html(&settled, &none);
            assert_eq!(html_again, html, "{md:?} settled as {settled:?}");
        }
    }

    #[test]
    fn typed_markdown_reads_as_expected() {
        let cases = [
            (
                "* a\n+ b",
                "<ul><li><p>a</p></li><li><p>b</p></li></ul><p></p>",
            ),
            (
                "1) a\n1) b",
                "<ol><li><p>a</p></li><li><p>b</p></li></ol><p></p>",
            ),
            ("#tag", "<p>#tag</p>"),
            ("-", "<ul><li><p></p></li></ul><p></p>"),
            ("**a***b*", "<p><strong>a</strong><em>b</em></p>"),
            // Bold ranks before italic, so the serializer reopens the italic.
            (
                "*a **b** c*",
                "<p><em>a </em><strong><em>b</em></strong><em> c</em></p>",
            ),
            (
                "```rust\nlet x = 1;\n```",
                "<pre><code>let x = 1;</code></pre><p></p>",
            ),
            ("**`x`**", "<p><code>x</code></p>"),
            ("[seg: intro]", "<p>[seg: intro]</p>"),
            (
                "[a](/relative#x)",
                &format!("<p>{}/relative#x\">a</a></p>", LINK_OPEN),
            ),
            ("```\nunclosed", "<pre><code>unclosed</code></pre><p></p>"),
            ("a\r\nb", "<p>a<br>b</p>"),
            ("> ", "<blockquote><p></p></blockquote><p></p>"),
        ];
        for (md, html) in cases {
            assert_eq!(markdown_to_note_html(md, &none), html, "{md:?}");
        }
    }

    const LINK_OPEN: &str = "<a target=\"_blank\" rel=\"noopener noreferrer nofollow\" class=\"text-note-accent underline\" href=\"";

    #[test]
    fn many_unclosed_delimiters_finish_quickly() {
        let md = "*a **b ~~c ==d ".repeat(2_000);
        let started = std::time::Instant::now();
        let html = markdown_to_note_html(&md, &none);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert!(!html.contains("<em>"));
    }
}
