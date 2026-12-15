import SwiftUI
import UIKit
import YapCore
import YapLibrary

/// A session's notes, edited as Markdown and saved in the desktop editor's HTML. Saves a second
/// after typing stops and whenever the editor closes, as the desktop does, and never writes a
/// note that didn't change. The first save of each visit keeps the note it replaces in the
/// version history, because the phone rewrites the whole note from its Markdown.
@Observable @MainActor
final class NoteDraft {
    enum SaveState: Equatable {
        case saved
        case failed(LibraryFailure)
    }

    let sessionID: String
    private let library: LibraryStore
    private(set) var text: String
    private(set) var saveState = SaveState.saved
    /// The Markdown the stored note reads as.
    @ObservationIgnored private var baseline: String
    @ObservationIgnored private var keptPreviousVersion = false
    @ObservationIgnored private var debounce: Task<Void, Never>?
    @ObservationIgnored private var retries = 0
    /// Runs after a save lands, so the library list can catch up.
    @ObservationIgnored var onSaved: () -> Void = {}

    static let debounce = Duration.seconds(1)
    static let retryBase = Duration.milliseconds(500)
    static let retryMax = Duration.seconds(15)
    static let maxRetries = 5

    init(sessionID: String, library: LibraryStore) throws {
        self.sessionID = sessionID
        self.library = library
        let stored = try library.notes(of: sessionID) ?? ""
        text = stored
        baseline = stored
    }

    var hasUnsavedChanges: Bool { text != baseline }

    func edit(_ newText: String) {
        guard newText != text else { return }
        text = newText
        schedule(after: Self.debounce)
    }

    /// Saves now, if anything changed.
    func flush() {
        debounce?.cancel()
        debounce = nil
        save()
    }

    private func schedule(after delay: Duration) {
        debounce?.cancel()
        debounce = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            self?.save()
        }
    }

    private func save() {
        guard hasUnsavedChanges else { return }
        let markdown = text
        do {
            try library.saveNotes(markdown, sessionID: sessionID, keepingPreviousVersion: !keptPreviousVersion)
            keptPreviousVersion = true
            baseline = markdown
            retries = 0
            saveState = .saved
            onSaved()
        } catch {
            saveState = .failed(LibraryFailure(error))
            // A transient failure (a busy database) retries with backoff; the text stays on screen.
            guard retries < Self.maxRetries else { return }
            let delay = min(Self.retryBase * (1 << retries), Self.retryMax)
            retries += 1
            schedule(after: delay)
        }
    }
}

/// The editor's handle on its text view, for the formatting bar.
@Observable @MainActor
final class NoteEditorController {
    private(set) var isEditing = false
    private(set) var block = NoteBlock.paragraph
    @ObservationIgnored weak var textView: UITextView?
    @ObservationIgnored var onChange: (String) -> Void = { _ in }

    func apply(_ edit: (NoteText) -> NoteText?) {
        guard let textView, let next = edit(NoteText(textView.text, selection: textView.selectedRange)) else { return }
        replace(with: next)
    }

    /// Applies `next` as the smallest replacement through the text input system, so typing,
    /// autocorrection and undo carry on around it; assigning the whole text would reset them.
    func replace(with next: NoteText) {
        guard let textView else { return }
        let old = textView.text as NSString
        let new = next.text as NSString
        var prefix = 0
        while prefix < old.length, prefix < new.length, old.character(at: prefix) == new.character(at: prefix) {
            prefix += 1
        }
        var suffix = 0
        while suffix < old.length - prefix, suffix < new.length - prefix,
              old.character(at: old.length - 1 - suffix) == new.character(at: new.length - 1 - suffix) {
            suffix += 1
        }
        if prefix < old.length - suffix || prefix < new.length - suffix,
           let start = textView.position(from: textView.beginningOfDocument, offset: prefix),
           let end = textView.position(from: start, offset: old.length - suffix - prefix),
           let range = textView.textRange(from: start, to: end) {
            textView.replace(range, withText: new.substring(with: NSRange(location: prefix, length: new.length - suffix - prefix)))
        }
        textView.selectedRange = next.selection
        NoteStyler.style(textView)
        onChange(textView.text)
        selectionChanged()
    }

    func selectionChanged() {
        guard let textView else { return }
        block = NoteMarkdown.block(at: textView.selectedRange.location, in: textView.text)
    }

    func editingChanged(_ editing: Bool) {
        isEditing = editing
    }

    func endEditing() {
        textView?.resignFirstResponder()
    }

    func focusAtEnd() {
        guard let textView else { return }
        textView.becomeFirstResponder()
        textView.selectedRange = NSRange(location: (textView.text as NSString).length, length: 0)
    }
}

struct NoteEditor: View {
    @Environment(CaptureModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase
    let draft: NoteDraft
    var focusOnAppear = false
    @State private var controller = NoteEditorController()
    @State private var linkPrompt = false
    @State private var linkURL = ""

    var body: some View {
        MarkdownTextView(text: draft.text, controller: controller) { draft.edit($0) }
            .overlay(alignment: .topLeading) {
                if draft.text.isEmpty {
                    // The desktop editor's placeholder.
                    Text("Write your notes here...")
                        .font(.body)
                        .foregroundStyle(.inkTertiary)
                        .padding(.horizontal, 16)
                        .padding(.top, NoteStyler.inset.top)
                        .allowsHitTesting(false)
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if case .failed(let failure) = draft.saveState {
                    Label(failure.noteSaveMessage, systemImage: "exclamationmark.circle")
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(.failure)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 8)
                        .background(.canvas)
                }
                if controller.isEditing {
                    FormatBar(controller: controller) { linkPrompt = true }
                }
            }
            .onAppear {
                draft.onSaved = { [model] in model.reloadLibrary() }
                if focusOnAppear { controller.focusAtEnd() }
            }
            .onDisappear { draft.flush() }
            .onChange(of: scenePhase) { _, phase in
                if phase != .active { draft.flush() }
            }
            .onChange(of: controller.isEditing) { _, editing in
                if !editing { draft.flush() }
            }
            .alert("Link", isPresented: $linkPrompt) {
                TextField("URL", text: $linkURL)
                    .keyboardType(.URL)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                Button("Cancel", role: .cancel) { linkURL = "" }
                Button("Add") {
                    let url = linkURL.trimmingCharacters(in: .whitespaces)
                    linkURL = ""
                    guard !url.isEmpty else { return }
                    controller.apply { NoteMarkdown.link(url, in: $0) }
                }
            }
    }
}

/// The desktop toolbar's block and inline controls, above the keyboard: heading level, bold,
/// italic, lists and checklist, link.
private struct FormatBar: View {
    let controller: NoteEditorController
    let addLink: () -> Void

    var body: some View {
        HStack(spacing: 2) {
            Menu {
                Button("Normal text") { set(.paragraph) }
                ForEach(1...4, id: \.self) { level in
                    Button("Heading \(level)") { set(.heading(level)) }
                }
            } label: {
                Text(headingLabel)
                    .font(.footnote.weight(.semibold).monospacedDigit())
                    .lineLimit(1)
                    .fixedSize()
                    .dynamicTypeSize(...DynamicTypeSize.large)
                    .padding(.horizontal, 6)
                    .frame(minWidth: 40, minHeight: 40)
                    .background(isHeading ? Color.controlFill : .clear, in: .rect(cornerRadius: 8))
            }
            .accessibilityLabel("Heading level")
            .accessibilityValue(headingLabel)
            Divider().frame(height: 20)
            tool("bold", "Bold") { controller.apply { NoteMarkdown.toggle(.bold, in: $0) } }
            tool("italic", "Italic") { controller.apply { NoteMarkdown.toggle(.italic, in: $0) } }
            tool("link", "Link", action: addLink)
            Divider().frame(height: 20)
            tool("list.bullet", "Bullet list", active: controller.block == .bullet) { set(.bullet) }
            tool("list.number", "Ordered list", active: controller.block == .numbered) { set(.numbered) }
            tool("checklist", "Checklist", active: controller.block == .checklist) { set(.checklist) }
            Spacer(minLength: 0)
            tool("keyboard.chevron.compact.down", "Done") { controller.endEditing() }
        }
        .font(.system(size: 17, weight: .medium))
        .foregroundStyle(.ink)
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
    }

    private var isHeading: Bool {
        if case .heading = controller.block { true } else { false }
    }

    private var headingLabel: String {
        if case .heading(let level) = controller.block { "H\(level)" } else { "Normal" }
    }

    private func set(_ block: NoteBlock) {
        controller.apply { NoteMarkdown.set(block, in: $0) }
    }

    private func tool(_ symbol: String, _ label: String, active: Bool = false, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .frame(width: 40, height: 40)
                .background(active ? Color.controlFill : .clear, in: .rect(cornerRadius: 8))
        }
        .accessibilityLabel(label)
        .accessibilityAddTraits(active ? .isSelected : [])
    }
}

/// The Markdown, in a text view that draws headings, emphasis and checklists, dims the syntax,
/// continues lists on Return and ticks a checkbox on tap.
private struct MarkdownTextView: UIViewRepresentable {
    let text: String
    let controller: NoteEditorController
    let onChange: (String) -> Void

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.backgroundColor = .clear
        view.font = NoteStyler.bodyFont
        view.textColor = .label
        view.adjustsFontForContentSizeCategory = true
        view.textContainerInset = NoteStyler.inset
        view.textContainer.lineFragmentPadding = 0
        view.keyboardDismissMode = .interactive
        view.alwaysBounceVertical = true
        view.autocapitalizationType = .sentences
        view.smartDashesType = .no
        view.smartQuotesType = .no
        view.accessibilityIdentifier = "noteEditor"
        view.accessibilityLabel = "Notes"
        view.delegate = context.coordinator
        view.text = text
        NoteStyler.style(view)
        let tap = UITapGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.tapped(_:)))
        tap.delegate = context.coordinator
        view.addGestureRecognizer(tap)
        controller.textView = view
        controller.onChange = onChange
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        controller.onChange = onChange
        // The draft only changes from this view, so a mismatch is a reload.
        if view.text != text, !view.isFirstResponder {
            view.text = text
            NoteStyler.style(view)
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator(controller: controller) }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate, UIGestureRecognizerDelegate {
        let controller: NoteEditorController

        init(controller: NoteEditorController) {
            self.controller = controller
        }

        func textView(_ textView: UITextView, shouldChangeTextIn range: NSRange, replacementText text: String) -> Bool {
            guard text == "\n", textView.markedTextRange == nil,
                  let next = NoteMarkdown.newline(in: NoteText(textView.text, selection: range)) else { return true }
            controller.replace(with: next)
            return false
        }

        func textViewDidChange(_ textView: UITextView) {
            // Styling mid-composition would break marked text (e.g. Japanese input).
            if textView.markedTextRange == nil { NoteStyler.style(textView) }
            controller.onChange(textView.text)
        }

        func textViewDidChangeSelection(_ textView: UITextView) {
            controller.selectionChanged()
        }

        func textViewDidBeginEditing(_ textView: UITextView) {
            controller.editingChanged(true)
        }

        func textViewDidEndEditing(_ textView: UITextView) {
            controller.editingChanged(false)
        }

        /// Only a tap on a checkbox is ours; every other tap places the caret as usual.
        func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
            checkboxToggle(gesture) != nil
        }

        func gestureRecognizer(_ g: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
            false
        }

        @objc func tapped(_ gesture: UITapGestureRecognizer) {
            guard let textView = gesture.view as? UITextView, let toggled = checkboxToggle(gesture) else { return }
            let selection = textView.selectedRange
            controller.replace(with: NoteText(toggled, selection: selection))
        }

        private func checkboxToggle(_ gesture: UIGestureRecognizer) -> String? {
            guard let textView = gesture.view as? UITextView,
                  let position = textView.closestPosition(to: gesture.location(in: textView)) else { return nil }
            let offset = textView.offset(from: textView.beginningOfDocument, to: position)
            return NoteMarkdown.toggleCheckbox(at: offset, in: textView.text)
        }
    }
}

/// The desktop editor's type scale on iOS text styles: H1 bold, H2 semibold, H3 and H4 medium.
/// Syntax is tertiary ink, a ticked item is struck through in secondary ink, and transcript
/// references and highlights sit on the control fill. No colour beyond the app's tokens.
@MainActor
enum NoteStyler {
    static let inset = UIEdgeInsets(top: 12, left: 16, bottom: 24, right: 16)
    static var bodyFont: UIFont { .preferredFont(forTextStyle: .body) }

    static func style(_ view: UITextView) {
        let storage = view.textStorage
        let full = NSRange(location: 0, length: storage.length)
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineSpacing = 3
        paragraph.paragraphSpacing = 4
        storage.beginEditing()
        storage.setAttributes([.font: bodyFont, .foregroundColor: UIColor.label, .paragraphStyle: paragraph], range: full)
        for span in NoteMarkdown.spans(in: storage.string) where NSMaxRange(span.range) <= storage.length {
            apply(span, to: storage)
        }
        storage.endEditing()
        view.typingAttributes = [.font: bodyFont, .foregroundColor: UIColor.label, .paragraphStyle: paragraph]
    }

    private static func apply(_ span: NoteStyleSpan, to storage: NSTextStorage) {
        let r = span.range
        switch span.kind {
        case .heading(let level):
            let (style, weight): (UIFont.TextStyle, UIFont.Weight) = switch level {
            case 1: (.title2, .bold)
            case 2: (.title3, .semibold)
            case 3: (.headline, .medium)
            default: (.body, .medium)
            }
            storage.addAttribute(.font, value: font(style, weight), range: r)
        case .bold:
            storage.addAttribute(.font, value: trait(.traitBold, in: storage, at: r), range: r)
        case .italic:
            storage.addAttribute(.font, value: trait(.traitItalic, in: storage, at: r), range: r)
        case .strike:
            storage.addAttribute(.strikethroughStyle, value: NSUnderlineStyle.single.rawValue, range: r)
        case .highlight:
            storage.addAttribute(.backgroundColor, value: UIColor.tertiarySystemFill, range: r)
        case .code:
            let size = bodyFont.pointSize * 0.9
            storage.addAttribute(.font, value: UIFont.monospacedSystemFont(ofSize: size, weight: .regular), range: r)
            storage.addAttribute(.backgroundColor, value: UIColor.tertiarySystemFill, range: r)
        case .link:
            storage.addAttribute(.underlineStyle, value: NSUnderlineStyle.single.rawValue, range: r)
        case .reference:
            storage.addAttribute(.font, value: font(.footnote, .medium), range: r)
            storage.addAttribute(.foregroundColor, value: UIColor.secondaryLabel, range: r)
            storage.addAttribute(.backgroundColor, value: UIColor.tertiarySystemFill, range: r)
        case .syntax:
            storage.addAttribute(.foregroundColor, value: UIColor.tertiaryLabel, range: r)
        case .done:
            storage.addAttribute(.strikethroughStyle, value: NSUnderlineStyle.single.rawValue, range: r)
            storage.addAttribute(.foregroundColor, value: UIColor.secondaryLabel, range: r)
        }
    }

    private static func font(_ style: UIFont.TextStyle, _ weight: UIFont.Weight) -> UIFont {
        let size = UIFont.preferredFont(forTextStyle: style).pointSize
        return UIFontMetrics(forTextStyle: style).scaledFont(for: .systemFont(ofSize: size, weight: weight))
    }

    private static func trait(_ trait: UIFontDescriptor.SymbolicTraits, in storage: NSTextStorage, at r: NSRange) -> UIFont {
        let current = storage.attribute(.font, at: r.location, effectiveRange: nil) as? UIFont ?? bodyFont
        let traits = current.fontDescriptor.symbolicTraits.union(trait)
        guard let descriptor = current.fontDescriptor.withSymbolicTraits(traits) else { return current }
        return UIFont(descriptor: descriptor, size: 0)
    }
}

private extension LibraryFailure {
    /// The note stays on screen, and the next change saves again.
    var noteSaveMessage: String {
        switch self {
        case .storageFull: "Couldn't save note. Free some space on this iPhone; your text stays here."
        case .newerVersion, .other: "Couldn't save note. Your text stays here, and YapStack tries again as you type."
        }
    }
}
