import Foundation
import Testing
@testable import YapCore

struct NoteMarkdownTests {
    private func note(_ marked: String) -> NoteText {
        // `|` marks the caret; `[` … `]` would clash with Markdown, so a selection is `«…»`.
        let ns = marked as NSString
        if let open = Optional(ns.range(of: "«")), open.location != NSNotFound {
            let close = ns.range(of: "»")
            let text = marked.replacingOccurrences(of: "«", with: "").replacingOccurrences(of: "»", with: "")
            return NoteText(text, selection: NSRange(location: open.location, length: close.location - open.location - 1))
        }
        let caret = ns.range(of: "|")
        return NoteText(marked.replacingOccurrences(of: "|", with: ""), selection: NSRange(location: caret.location, length: 0))
    }

    private func marked(_ n: NoteText) -> String {
        let ns = n.text as NSString
        if n.selection.length == 0 { return ns.replacingCharacters(in: n.selection, with: "|") }
        return ns.replacingCharacters(in: n.selection, with: "«" + ns.substring(with: n.selection) + "»")
    }

    @Test func boldWrapsAndUnwrapsTheSelection() {
        let wrapped = NoteMarkdown.toggle(.bold, in: note("Ship «Friday» now"))
        #expect(marked(wrapped) == "Ship **«Friday»** now")
        #expect(marked(NoteMarkdown.toggle(.bold, in: wrapped)) == "Ship «Friday» now")
    }

    @Test func italicInsideBoldIsAddedNotRemoved() {
        let n = NoteMarkdown.toggle(.italic, in: note("**«x»**"))
        #expect(marked(n) == "***«x»***")
    }

    @Test func anEmptySelectionGetsAPairWithTheCaretInside() {
        #expect(marked(NoteMarkdown.toggle(.italic, in: note("a |b"))) == "a *|*b")
    }

    @Test func tappingAgainStepsPastTheCloser() {
        var n = NoteMarkdown.toggle(.bold, in: note("On |"))
        n.text.insert(contentsOf: "Friday", at: n.text.index(n.text.startIndex, offsetBy: n.selection.location))
        n.selection.location += 6
        #expect(marked(n) == "On **Friday|**")
        #expect(marked(NoteMarkdown.toggle(.bold, in: n)) == "On **Friday**|")
        // An italic caret before a bold closer opens a new italic pair instead.
        #expect(marked(NoteMarkdown.toggle(.italic, in: note("**a|**"))) == "**a*|***")
    }

    @Test func headingsReplaceAndToggleOff() {
        let h2 = NoteMarkdown.set(.heading(2), in: note("Pl|an"))
        #expect(marked(h2) == "## Pl|an")
        #expect(marked(NoteMarkdown.set(.heading(1), in: h2)) == "# Pl|an")
        #expect(marked(NoteMarkdown.set(.heading(2), in: h2)) == "Pl|an")
        #expect(marked(NoteMarkdown.set(.paragraph, in: note("- [ ] Ta|sk"))) == "Ta|sk")
    }

    @Test func listsApplyToEverySelectedLine() {
        let n = NoteMarkdown.set(.numbered, in: note("«one\ntwo\nthree»\nafter"))
        #expect(n.text == "1. one\n2. two\n3. three\nafter")
        let checklist = NoteMarkdown.set(.checklist, in: NoteText(n.text, selection: n.selection))
        #expect(checklist.text == "- [ ] one\n- [ ] two\n- [ ] three\nafter")
        #expect(NoteMarkdown.set(.checklist, in: checklist).text == "one\ntwo\nthree\nafter")
    }

    @Test func returnContinuesALikeTheDesktop() {
        #expect(marked(NoteMarkdown.newline(in: note("- milk|"))!) == "- milk\n- |")
        #expect(marked(NoteMarkdown.newline(in: note("  - [x] done|"))!) == "  - [x] done\n  - [ ] |")
        #expect(marked(NoteMarkdown.newline(in: note("3. three|\nafter"))!) == "3. three\n4. |\nafter")
        #expect(marked(NoteMarkdown.newline(in: note("- milk\n- |"))!) == "- milk\n|")
        #expect(NoteMarkdown.newline(in: note("plain|")) == nil)
        #expect(NoteMarkdown.newline(in: note("## Head|")) == nil)
    }

    @Test func tappingACheckboxTicksIt() {
        let text = "Plan\n- [ ] Send recap\n- [x] Book room"
        let box = (text as NSString).range(of: "[ ]").location + 1
        #expect(NoteMarkdown.toggleCheckbox(at: box, in: text) == "Plan\n- [x] Send recap\n- [x] Book room")
        let ticked = (text as NSString).range(of: "[x]").location
        #expect(NoteMarkdown.toggleCheckbox(at: ticked, in: text) == "Plan\n- [ ] Send recap\n- [ ] Book room")
        #expect(NoteMarkdown.toggleCheckbox(at: 2, in: text) == nil)
        let body = (text as NSString).range(of: "recap").location
        #expect(NoteMarkdown.toggleCheckbox(at: body, in: text) == nil)
    }

    @Test func linksUseTheSelectionAsTheLabel() {
        #expect(NoteMarkdown.link("https://a.example", in: note("See «the doc»")).text == "See [the doc](https://a.example)")
        #expect(NoteMarkdown.link("https://a.example", in: note("See |")).text == "See [https://a.example](https://a.example)")
    }

    @Test func theBlockUnderTheCaret() {
        let text = "# Title\n- [ ] task\n2. two\nplain"
        #expect(NoteMarkdown.block(at: 2, in: text) == .heading(1))
        #expect(NoteMarkdown.block(at: 12, in: text) == .checklist)
        #expect(NoteMarkdown.block(at: 22, in: text) == .numbered)
        #expect(NoteMarkdown.block(at: (text as NSString).length, in: text) == .paragraph)
    }

    @Test func spansStyleHeadingsMarksAndSyntax() {
        let text = "## Plan\nShip **Friday** at [seg:abc] see [doc](https://x.example)\n- [x] Done"
        let spans = NoteMarkdown.spans(in: text)
        let ns = text as NSString
        func has(_ kind: NoteStyleSpan.Kind, _ s: String) -> Bool {
            spans.contains(NoteStyleSpan(kind, ns.range(of: s)))
        }
        #expect(has(.heading(2), "Plan"))
        #expect(has(.syntax, "## "))
        #expect(has(.bold, "**Friday**"))
        #expect(has(.reference, "[seg:abc]"))
        #expect(has(.link, "[doc](https://x.example)"))
        #expect(has(.syntax, "](https://x.example)"))
        #expect(has(.done, "Done"))
        #expect(!spans.contains { $0.kind == .italic })
    }
}
