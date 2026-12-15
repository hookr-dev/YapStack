//! Note HTML (the Tiptap editor's output) to Markdown. A small walker over
//! the tags the editor emits: paragraphs, headings, bullet, ordered and task
//! lists, quotes, code, rules, bold, italic, strike, highlight, links and
//! segment-reference pills, which become `[seg:ID]` citation tokens. Any
//! other tag keeps its text and drops its markup. [`markdown_to_note_html`]
//! goes the other way.

mod to_html;

pub use to_html::markdown_to_note_html;

/// Converts one note's HTML to Markdown.
pub fn note_to_markdown(html: &str) -> String {
    let mut w = Writer::default();
    let mut rest = html;
    while !rest.is_empty() {
        match rest.find('<') {
            Some(0) => match Tag::parse(rest) {
                Some((tag, len)) => {
                    w.tag(&tag);
                    rest = &rest[len..];
                }
                None => {
                    w.text("<");
                    rest = &rest[1..];
                }
            },
            Some(i) => {
                w.text(&decode_entities(&rest[..i]));
                rest = &rest[i..];
            }
            None => {
                w.text(&decode_entities(rest));
                rest = "";
            }
        }
    }
    w.finish()
}

#[derive(Debug)]
struct Tag {
    name: String,
    closing: bool,
    attrs: Vec<(String, String)>,
}

impl Tag {
    /// Parses the tag at the start of `s`; returns it and its length.
    fn parse(s: &str) -> Option<(Tag, usize)> {
        let end = s.find('>')?;
        let inner = s[1..end].trim();
        let (closing, inner) = match inner.strip_prefix('/') {
            Some(rest) => (true, rest),
            None => (false, inner),
        };
        let inner = inner.trim_end_matches('/').trim();
        let name_len = inner
            .find(|c: char| c.is_whitespace())
            .unwrap_or(inner.len());
        let name = inner[..name_len].to_ascii_lowercase();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        Some((
            Tag {
                name,
                closing,
                attrs: parse_attrs(&inner[name_len..]),
            },
            end + 1,
        ))
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

fn parse_attrs(mut s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    loop {
        s = s.trim_start();
        let key_len = s
            .find(|c: char| c == '=' || c.is_whitespace())
            .unwrap_or(s.len());
        if key_len == 0 {
            return out;
        }
        let key = s[..key_len].to_ascii_lowercase();
        s = s[key_len..].trim_start();
        let value = match s.strip_prefix('=') {
            Some(after) => {
                let after = after.trim_start();
                let (value, rest) = match after.chars().next() {
                    Some(q @ ('"' | '\'')) => {
                        let body = &after[1..];
                        let close = body.find(q).unwrap_or(body.len());
                        (&body[..close], body.get(close + 1..).unwrap_or(""))
                    }
                    _ => {
                        let len = after.find(char::is_whitespace).unwrap_or(after.len());
                        (&after[..len], &after[len..])
                    }
                };
                s = rest;
                decode_entities(value)
            }
            None => String::new(),
        };
        out.push((key, value));
    }
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let decoded = rest.find(';').filter(|&j| j <= 10).and_then(|j| {
            let ent = &rest[1..j];
            let ch = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => ent
                    .strip_prefix("#x")
                    .or_else(|| ent.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32),
            };
            ch.map(|c| (c, j + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

enum List {
    Bullet,
    Ordered(u32),
}

#[derive(Default)]
struct Writer {
    out: String,
    lists: Vec<List>,
    quote_depth: usize,
    in_pre: bool,
    /// Inside a segment pill: its label text is replaced by the token.
    pill_depth: usize,
    /// Open spans, so the pill's own `</span>` is recognised.
    spans: Vec<bool>,
    links: Vec<String>,
    /// A list marker was just written; the item's first paragraph continues
    /// on its line.
    after_marker: bool,
}

impl Writer {
    fn tag(&mut self, tag: &Tag) {
        if tag.name == "span" {
            return self.span(tag);
        }
        if self.pill_depth > 0 {
            return;
        }
        match (tag.name.as_str(), tag.closing) {
            ("p" | "div", false) => self.block(),
            ("p" | "div", true) => self.end_line(),
            (h @ ("h1" | "h2" | "h3" | "h4" | "h5" | "h6"), false) => {
                self.block();
                let level = h[1..].parse().unwrap_or(1);
                self.write(&format!("{} ", "#".repeat(level)));
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => self.end_line(),
            ("ul", false) => self.open_list(List::Bullet),
            ("ol", false) => {
                let start = tag.attr("start").and_then(|s| s.parse().ok()).unwrap_or(1);
                self.open_list(List::Ordered(start));
            }
            ("ul" | "ol", true) => {
                self.lists.pop();
                self.end_line();
            }
            ("li", false) => self.item(tag.attr("data-checked")),
            ("li", true) => self.end_line(),
            ("blockquote", false) => {
                self.block();
                self.quote_depth += 1;
            }
            ("blockquote", true) => {
                self.quote_depth = self.quote_depth.saturating_sub(1);
                self.end_line();
            }
            ("pre", false) => {
                self.block();
                self.write("```\n");
                self.in_pre = true;
            }
            ("pre", true) => {
                self.in_pre = false;
                if !self.out.ends_with('\n') {
                    self.out.push('\n');
                }
                self.write("```\n");
            }
            ("hr", _) => {
                self.block();
                self.write("---\n");
            }
            ("br", _) => self.newline(),
            ("strong" | "b", _) => self.write("**"),
            ("em" | "i", _) => self.write("*"),
            ("s" | "del" | "strike", _) => self.write("~~"),
            ("mark", _) => self.write("=="),
            ("code", _) if !self.in_pre => self.write("`"),
            ("a", false) => {
                self.links
                    .push(tag.attr("href").unwrap_or_default().to_owned());
                self.write("[");
            }
            ("a", true) => {
                let href = self.links.pop().unwrap_or_default();
                self.write(&format!("]({href})"));
            }
            _ => {}
        }
    }

    fn span(&mut self, tag: &Tag) {
        if tag.closing {
            if self.spans.pop() == Some(true) {
                self.pill_depth -= 1;
            }
            return;
        }
        let pill = tag.attr("data-segment-ref").is_some();
        self.spans.push(pill);
        if pill {
            if self.pill_depth == 0 {
                if let Some(id) = tag.attr("data-segment-id").filter(|id| !id.is_empty()) {
                    self.write(&format!("[seg:{id}]"));
                }
            }
            self.pill_depth += 1;
        }
    }

    fn open_list(&mut self, list: List) {
        if self.lists.is_empty() {
            self.block();
        } else {
            self.end_line();
        }
        self.lists.push(list);
    }

    fn item(&mut self, checked: Option<&str>) {
        self.end_line();
        let marker = match (self.lists.last_mut(), checked) {
            (_, Some("true")) => "- [x] ".to_owned(),
            (_, Some(_)) => "- [ ] ".to_owned(),
            (Some(List::Ordered(n)), None) => {
                let m = format!("{n}. ");
                *n += 1;
                m
            }
            _ => "- ".to_owned(),
        };
        let indent = "  ".repeat(self.lists.len().saturating_sub(1));
        self.line_prefix();
        self.out.push_str(&indent);
        self.out.push_str(&marker);
        self.after_marker = true;
    }

    fn text(&mut self, text: &str) {
        if self.pill_depth > 0 || text.is_empty() {
            return;
        }
        if self.in_pre {
            for (i, line) in text.split('\n').enumerate() {
                if i > 0 {
                    self.out.push('\n');
                }
                self.write(line);
            }
            return;
        }
        // HTML whitespace collapses to one space, and none at a line start.
        let mut space_ok = !(self.at_line_start() || self.after_marker || self.out.ends_with(' '));
        let mut collapsed = String::with_capacity(text.len());
        let mut pending = false;
        for c in text.chars() {
            if c.is_whitespace() {
                pending = true;
                continue;
            }
            if pending && space_ok {
                collapsed.push(' ');
            }
            pending = false;
            space_ok = true;
            collapsed.push(c);
        }
        if pending && space_ok {
            collapsed.push(' ');
        }
        if !collapsed.is_empty() {
            self.write(&collapsed);
        }
    }

    /// Writes inline text, starting the line with the quote and list prefix.
    fn write(&mut self, s: &str) {
        if self.at_line_start() && !self.after_marker {
            self.line_prefix();
            if !self.lists.is_empty() && !self.in_pre {
                self.out.push_str(&"  ".repeat(self.lists.len()));
            }
        }
        self.after_marker = false;
        self.out.push_str(s);
    }

    fn line_prefix(&mut self) {
        for _ in 0..self.quote_depth {
            self.out.push_str("> ");
        }
    }

    fn at_line_start(&self) -> bool {
        self.out.is_empty() || self.out.ends_with('\n')
    }

    fn newline(&mut self) {
        self.out.push('\n');
        self.after_marker = false;
    }

    fn end_line(&mut self) {
        if !self.at_line_start() {
            self.newline();
        }
    }

    /// Starts a block: a blank line before it, except as an item's first
    /// paragraph or inside a list.
    fn block(&mut self) {
        if self.after_marker {
            return;
        }
        self.end_line();
        if !self.out.is_empty() && self.lists.is_empty() {
            self.line_prefix();
            self.newline();
        }
    }

    /// Trims trailing spaces and collapses blank-line runs (a bare `>` line
    /// counts as blank).
    fn finish(self) -> String {
        let blank = |l: &str| l.trim_start_matches(['>', ' ']).is_empty();
        let mut lines: Vec<&str> = Vec::new();
        for line in self.out.lines().map(str::trim_end) {
            if blank(line) && lines.last().is_none_or(|l| blank(l)) {
                continue;
            }
            lines.push(line);
        }
        while lines.last().is_some_and(|l| blank(l)) {
            lines.pop();
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_headings_and_marks() {
        let html = "<h2>Decisions</h2><p>We <strong>ship</strong> the <em>JSON</em> export &amp; drop <s>CSV</s>.</p><p>Second&nbsp;para<br>next line</p>";
        assert_eq!(
            note_to_markdown(html),
            "## Decisions\n\nWe **ship** the *JSON* export & drop ~~CSV~~.\n\nSecond para\nnext line"
        );
    }

    #[test]
    fn segment_pills_become_citation_tokens() {
        let html = r#"<p>Agreed <span data-segment-ref="" data-segment-id="seg-42" data-timestamp="12:05" data-offset="725">12:05</span> and <span data-segment-ref="" data-segment-id="seg-7" data-timestamp="" data-offset="0"></span>.</p>"#;
        assert_eq!(
            note_to_markdown(html),
            "Agreed [seg:seg-42] and [seg:seg-7]."
        );
    }

    #[test]
    fn plain_spans_keep_their_text() {
        assert_eq!(
            note_to_markdown(r#"<p><span class="x">kept</span> <mark>hot</mark></p>"#),
            "kept ==hot=="
        );
    }

    #[test]
    fn nested_and_ordered_lists() {
        let html = "<ul><li><p>One</p><ul><li><p>One a</p></li></ul></li><li><p>Two</p></li></ul><ol start=\"3\"><li><p>Three</p></li><li><p>Four</p></li></ol>";
        assert_eq!(
            note_to_markdown(html),
            "- One\n  - One a\n- Two\n\n3. Three\n4. Four"
        );
    }

    #[test]
    fn task_lists() {
        let html = r#"<ul data-type="taskList"><li data-checked="true" data-type="taskItem"><label><input type="checkbox" checked="checked"><span></span></label><div><p>Send recap</p></div></li><li data-checked="false" data-type="taskItem"><label><input type="checkbox"><span></span></label><div><p>File ticket</p></div></li></ul>"#;
        assert_eq!(
            note_to_markdown(html),
            "- [x] Send recap\n- [ ] File ticket"
        );
    }

    #[test]
    fn quotes_code_links_and_rules() {
        let html = "<blockquote><p>Quoted line</p></blockquote><pre><code class=\"language-rust\">fn main() {\n    x &lt; y\n}</code></pre><hr><p>See <a href=\"https://example.com/a?b=1&amp;c=2\">the doc</a> and <code>cargo test</code>.</p>";
        assert_eq!(
            note_to_markdown(html),
            "> Quoted line\n\n```\nfn main() {\n    x < y\n}\n```\n\n---\n\nSee [the doc](https://example.com/a?b=1&c=2) and `cargo test`."
        );
    }

    #[test]
    fn empty_and_plain_inputs() {
        assert_eq!(note_to_markdown(""), "");
        assert_eq!(note_to_markdown("<p></p>"), "");
        assert_eq!(note_to_markdown("just text, 3 < 4"), "just text, 3 < 4");
        assert_eq!(
            note_to_markdown("&#169; &#x1F600; &bogus; & done"),
            "© 😀 &bogus; & done"
        );
    }
}
