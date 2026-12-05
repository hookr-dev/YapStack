import Foundation

/// Text plus a selection in UTF-16 offsets, as a text view holds them.
public struct NoteText: Equatable, Sendable {
    public var text: String
    public var selection: NSRange

    public init(_ text: String, selection: NSRange? = nil) {
        self.text = text
        self.selection = selection ?? NSRange(location: (text as NSString).length, length: 0)
    }
}

/// A block the formatting bar can turn lines into, as the desktop's toolbar does.
public enum NoteBlock: Equatable, Sendable {
    case paragraph
    case heading(Int)
    case bullet
    case numbered
    case checklist
}

/// An inline mark the formatting bar wraps a selection in.
public enum NoteMark: String, Sendable {
    case bold = "**"
    case italic = "*"
}

/// Edits on the notes' Markdown subset (the one `markdown_to_note_html` reads), done the way the
/// desktop editor's toolbar and keys behave.
public enum NoteMarkdown {
    /// Wraps the selection in `mark`, or unwraps it when it's already wrapped. With nothing
    /// selected, the caret lands between a new pair; tapped again before the closing marker, it
    /// steps past it, so a word can be typed bold and the text go on plain.
    public static func toggle(_ mark: NoteMark, in note: NoteText) -> NoteText {
        let ns = note.text as NSString
        let m = mark.rawValue as NSString
        let r = note.selection
        let before = NSRange(location: r.location - m.length, length: m.length)
        let after = NSRange(location: r.location + r.length, length: m.length)
        if before.location >= 0, after.location + after.length <= ns.length,
           ns.substring(with: before) == mark.rawValue, ns.substring(with: after) == mark.rawValue,
           !(mark == .italic && isDoubled(ns, before: before, after: after)) {
            let out = ns.replacingCharacters(in: after, with: "") as NSString
            return NoteText(
                out.replacingCharacters(in: before, with: ""),
                selection: NSRange(location: before.location, length: r.length)
            )
        }
        if r.length == 0, after.location + after.length <= ns.length, ns.substring(with: after) == mark.rawValue,
           !(mark == .italic && after.location + 2 <= ns.length && ns.substring(with: NSRange(location: after.location, length: 2)) == "**") {
            return NoteText(note.text, selection: NSRange(location: after.location + after.length, length: 0))
        }
        let inner = ns.substring(with: r)
        let wrapped = mark.rawValue + inner + mark.rawValue
        return NoteText(
            ns.replacingCharacters(in: r, with: wrapped),
            selection: NSRange(location: r.location + m.length, length: r.length)
        )
    }

    /// `**x**` seen from its inner stars isn't an italic pair.
    private static func isDoubled(_ ns: NSString, before: NSRange, after: NSRange) -> Bool {
        let outerBefore = before.location - 1
        let outerAfter = after.location + after.length
        return outerBefore >= 0 && outerAfter < ns.length
            && ns.substring(with: NSRange(location: outerBefore, length: 1)) == "*"
            && ns.substring(with: NSRange(location: outerAfter, length: 1)) == "*"
    }

    /// Turns every line the selection touches into `block`. A line already of that kind goes
    /// back to a paragraph, as the desktop's toggles do.
    public static func set(_ block: NoteBlock, in note: NoteText) -> NoteText {
        let ns = note.text as NSString
        let lines = ns.lineRange(for: note.selection)
        let original = ns.substring(with: lines)
        let endsWithNewline = original.hasSuffix("\n")
        var parts = original.components(separatedBy: "\n")
        if endsWithNewline { parts.removeLast() }
        let parsed = parts.map(parse)
        let allAlready = parsed.allSatisfy { $0.block == block }
        let target = allAlready ? .paragraph : block
        var number = 1
        let rewritten = parsed.map { line -> String in
            let prefix: String
            switch target {
            case .paragraph: prefix = ""
            case .heading(let level): prefix = String(repeating: "#", count: level) + " "
            case .bullet: prefix = "- "
            case .checklist: prefix = line.checked ? "- [x] " : "- [ ] "
            case .numbered:
                prefix = "\(number). "
                number += 1
            }
            let isList = [.bullet, .numbered, .checklist].contains(target)
            return (isList ? line.indent : "") + prefix + line.body
        }
        let replacement = rewritten.joined(separator: "\n") + (endsWithNewline ? "\n" : "")
        let text = ns.replacingCharacters(in: lines, with: replacement)
        let delta = (replacement as NSString).length - lines.length
        // One line: the caret keeps its place in the line's text.
        let selection: NSRange
        if parts.count == 1 {
            let oldPrefix = (original as NSString).length - (parsed[0].body as NSString).length - (endsWithNewline ? 1 : 0)
            let newPrefix = (rewritten[0] as NSString).length - (parsed[0].body as NSString).length
            let offsetInBody = max(0, note.selection.location - lines.location - oldPrefix)
            selection = NSRange(location: lines.location + newPrefix + offsetInBody, length: note.selection.length)
        } else {
            selection = NSRange(location: lines.location, length: lines.length + delta - (endsWithNewline ? 1 : 0))
        }
        return NoteText(text, selection: selection)
    }

    /// The block under the caret, for the formatting bar's active state.
    public static func block(at location: Int, in text: String) -> NoteBlock {
        let ns = text as NSString
        let line = ns.substring(with: ns.lineRange(for: NSRange(location: min(location, ns.length), length: 0)))
        return parse(line.trimmingCharacters(in: .newlines)).block
    }

    /// Return on a list line: the next line starts with the same marker, numbered on, a checkbox
    /// unchecked. Return on an empty item ends the list. Nil when Return needs nothing special.
    public static func newline(in note: NoteText) -> NoteText? {
        guard note.selection.length == 0 else { return nil }
        let ns = note.text as NSString
        let lineRange = ns.lineRange(for: NSRange(location: note.selection.location, length: 0))
        let lineEnd = lineRange.location + lineRange.length - (ns.substring(with: lineRange).hasSuffix("\n") ? 1 : 0)
        let line = parse(ns.substring(with: NSRange(location: lineRange.location, length: lineEnd - lineRange.location)))
        let next: String
        switch line.block {
        case .bullet: next = "- "
        case .checklist: next = "- [ ] "
        case .numbered: next = "\(line.number + 1). "
        case .paragraph, .heading: return nil
        }
        if line.body.isEmpty {
            let text = ns.replacingCharacters(
                in: NSRange(location: lineRange.location, length: lineEnd - lineRange.location),
                with: ""
            )
            return NoteText(text, selection: NSRange(location: lineRange.location, length: 0))
        }
        let insert = "\n" + line.indent + next
        return NoteText(
            ns.replacingCharacters(in: note.selection, with: insert),
            selection: NSRange(location: note.selection.location + (insert as NSString).length, length: 0)
        )
    }

    /// Ticks or unticks the checkbox at `location`, when there is one there.
    public static func toggleCheckbox(at location: Int, in text: String) -> String? {
        let ns = text as NSString
        guard location <= ns.length else { return nil }
        let lineRange = ns.lineRange(for: NSRange(location: location, length: 0))
        let line = ns.substring(with: lineRange)
        let parsed = parse(line.trimmingCharacters(in: .newlines))
        guard parsed.block == .checklist else { return nil }
        let box = NSRange(location: lineRange.location + (parsed.indent as NSString).length + 2, length: 3)
        guard location >= box.location - 2, location <= box.location + box.length else { return nil }
        return ns.replacingCharacters(in: box, with: parsed.checked ? "[ ]" : "[x]")
    }

    /// Inserts a link to `url` labelled with the selection, or with the address itself.
    public static func link(_ url: String, in note: NoteText) -> NoteText {
        let ns = note.text as NSString
        let label = note.selection.length > 0 ? ns.substring(with: note.selection) : url
        let inserted = "[\(label)](\(url))"
        return NoteText(
            ns.replacingCharacters(in: note.selection, with: inserted),
            selection: NSRange(location: note.selection.location + (inserted as NSString).length, length: 0)
        )
    }

    struct Line {
        var indent: String
        var block: NoteBlock
        var number = 1
        var checked = false
        var body: String
    }

    static func parse(_ line: String) -> Line {
        let indent = String(line.prefix { $0 == " " || $0 == "\t" })
        let rest = line.dropFirst(indent.count)
        if indent.isEmpty, let hashes = Optional(rest.prefix { $0 == "#" }.count), (1...6).contains(hashes) {
            let after = rest.dropFirst(hashes)
            if after.isEmpty || after.hasPrefix(" ") {
                return Line(indent: "", block: .heading(hashes), body: String(after.drop { $0 == " " }))
            }
        }
        for bullet in ["- ", "* ", "+ "] where rest.hasPrefix(bullet) || rest == bullet.dropLast() {
            let body = rest.dropFirst(min(2, rest.count))
            for (box, checked) in [("[ ]", false), ("[x]", true), ("[X]", true)] where body.hasPrefix(box) {
                let after = body.dropFirst(3)
                if after.isEmpty || after.hasPrefix(" ") {
                    return Line(indent: indent, block: .checklist, checked: checked, body: String(after.dropFirst(after.isEmpty ? 0 : 1)))
                }
            }
            return Line(indent: indent, block: .bullet, body: String(body))
        }
        let digits = rest.prefix(while: \.isNumber)
        if !digits.isEmpty, digits.count <= 9, let number = Int(digits) {
            let after = rest.dropFirst(digits.count)
            if let mark = after.first, mark == "." || mark == ")" {
                let body = after.dropFirst()
                if body.isEmpty || body.hasPrefix(" ") {
                    return Line(indent: indent, block: .numbered, number: number, body: String(body.dropFirst(body.isEmpty ? 0 : 1)))
                }
            }
        }
        return Line(indent: indent, block: .paragraph, body: String(rest))
    }
}

/// What the editor draws over the Markdown: heading sizes, emphasis, and dimmed syntax.
public struct NoteStyleSpan: Equatable, Sendable {
    public enum Kind: Equatable, Sendable {
        case heading(Int)
        case bold
        case italic
        case strike
        case highlight
        case code
        case link
        case reference
        /// Markdown syntax: markers, list bullets, a link's address.
        case syntax
        /// A ticked checklist item's text.
        case done
    }

    public let kind: Kind
    public let range: NSRange

    public init(_ kind: Kind, _ range: NSRange) {
        self.kind = kind
        self.range = range
    }
}

extension NoteMarkdown {
    /// The spans the editor styles. Display only: what's saved is the Rust conversion's reading.
    public static func spans(in text: String) -> [NoteStyleSpan] {
        let ns = text as NSString
        var spans: [NoteStyleSpan] = []
        var location = 0
        var inFence = false
        for line in text.components(separatedBy: "\n") {
            let length = (line as NSString).length
            let range = NSRange(location: location, length: length)
            defer { location += length + 1 }
            if line.trimmingCharacters(in: .whitespaces).hasPrefix("```") {
                inFence.toggle()
                spans.append(NoteStyleSpan(.syntax, range))
                continue
            }
            if inFence {
                spans.append(NoteStyleSpan(.code, range))
                continue
            }
            let parsed = parse(line)
            let prefix = length - (parsed.body as NSString).length
            if prefix > 0 {
                spans.append(NoteStyleSpan(.syntax, NSRange(location: location, length: prefix)))
            }
            let body = NSRange(location: location + prefix, length: length - prefix)
            switch parsed.block {
            case .heading(let level): spans.append(NoteStyleSpan(.heading(level), body))
            case .checklist where parsed.checked: spans.append(NoteStyleSpan(.done, body))
            default: break
            }
            if line.hasPrefix(">") {
                spans.append(NoteStyleSpan(.syntax, NSRange(location: location, length: 1)))
            }
            for (pattern, kind, marker) in inlinePatterns {
                for match in pattern.matches(in: text, range: body) {
                    let r = match.range
                    spans.append(NoteStyleSpan(kind, r))
                    if kind == .link {
                        let close = ns.range(of: "](", range: r)
                        spans.append(NoteStyleSpan(.syntax, NSRange(location: r.location, length: 1)))
                        spans.append(NoteStyleSpan(.syntax, NSRange(location: close.location, length: r.location + r.length - close.location)))
                    } else if marker > 0 {
                        spans.append(NoteStyleSpan(.syntax, NSRange(location: r.location, length: marker)))
                        spans.append(NoteStyleSpan(.syntax, NSRange(location: r.location + r.length - marker, length: marker)))
                    }
                }
            }
        }
        return spans
    }

    // Static regexes are immutable and safe to share.
    nonisolated(unsafe) private static let inlinePatterns: [(NSRegularExpression, NoteStyleSpan.Kind, Int)] = [
        (try! NSRegularExpression(pattern: #"\*\*(?=\S)[^\n]*?\S\*\*"#), .bold, 2),
        (try! NSRegularExpression(pattern: #"(?<![*\w])\*(?=[^\s*])[^*\n]*?[^\s*]?\*(?!\*)"#), .italic, 1),
        (try! NSRegularExpression(pattern: #"~~(?=\S)[^\n]*?\S~~"#), .strike, 2),
        (try! NSRegularExpression(pattern: #"==(?=\S)[^\n]*?\S=="#), .highlight, 2),
        (try! NSRegularExpression(pattern: #"`[^`\n]+`"#), .code, 1),
        (try! NSRegularExpression(pattern: #"\[seg:[^\]\s]+\]"#), .reference, 0),
        (try! NSRegularExpression(pattern: #"(?<!\[seg:)\[[^\]\n]+\]\([^)\s]+\)"#), .link, 0),
    ]
}
