import AVFoundation
import SwiftUI
import UIKit
import os
import YapCore
import YapKeyboardUI
import YapPolish

/// Each tap takes one route (`DictationRoute`): the app's warm session dictates and posts the
/// text back; otherwise the keyboard records through a web view and transcribes with Apple's
/// on-device dictation model itself; otherwise YapStack opens. Every route's text goes through
/// `deliver`, which applies the chosen slot (`DictationPipeline`), then inserts through `insert`.
final class KeyboardViewController: UIInputViewController {
    let state = KeyboardState()
    /// Nil without Full Access: the App Group is unreachable.
    private var exchange: DictationExchange?
    private var observers: [DarwinNotificationObserver] = []
    private let level = DarwinNotifyState(name: DictationSignal.level)
    private var levelTimer: Timer?
    private var acknowledgement: Task<Void, Never>?
    /// How long after Stop the keyboard waits for the app's `.finishing` before it lets other
    /// audio resume itself.
    private static let stopReleaseFallback: Duration = .milliseconds(1_500)
    private var receiptDismissal: Task<Void, Never>?
    /// Re-reads the session when its countdown runs out, in case the app isn't alive to say so.
    private var availabilityExpiry: Task<Void, Never>?

    /// The keyboard's own dictation in progress.
    private var ownDictation: InKeyboardDictation?
    /// True while a tap is being routed, so a second tap can't start another.
    private var isRouting = false

    private let pipeline = DictationPipeline(polisher: RustPolisher(), rewriter: TextRewriter(keys: ProviderKeychain()))
    /// The slot's AI rewrite in progress: the polished text Skip inserts, and the document as it
    /// was, so the result goes in only if nothing moved (`DocumentSnapshot`).
    private var rewrite: PendingRewrite?
    /// A dictation waiting in the strip whose slot rewrite hasn't run: tapping Insert runs it.
    private var rescuedRewrite: RewriteInput?
    /// The user's own edits (keys, deletes, cursor moves, picked suggestions), for the snapshot.
    private var edits = 0

    private let suggestions = TypingSuggestions()
    /// Settings › Keyboard's Autocorrect and Haptics, read each time the keyboard appears.
    private var typing = TypingPreferences()
    /// The words typed with these keys since the cursor last moved some other way: all the
    /// predictions learn from.
    private var run = TypedRun()
    /// The text before the cursor after this keyboard's own last edit. A document callback that
    /// finds anything else means the text or the cursor moved some other way, which ends the run.
    private var afterOwnEdit: String?
    private var heightConstraint: NSLayoutConstraint?
    /// When the last space was typed, for the double-space period.
    private var lastSpace: Date?
    private let memory = MemoryFootprint()
    /// Frequently used emoji and chosen tones: the App Group with Full Access, else this keyboard's own.
    private let emojiUsage = EmojiUsageStore(defaults: [KeyboardPreference.shared, .standard].compactMap { $0 })
    /// The emoji catalog is being read off the main thread for a keyword lookup.
    private var loadingEmoji = false
    /// Raised whenever the catalog is released, so a read already under way doesn't bring it back.
    private var emojiGeneration = 0
    /// After a memory warning the suggestion bar stops reading the catalog until the keyboard next
    /// appears; the panel still reads it when opened.
    private var emojiSuggestionsHeld = false
    /// Set while `viewWillAppear` restores the face, so that height change never animates.
    private var appliesLayoutInstantly = false
    private static let holdOffKey = "inKeyboardFailureHoldOff"
    /// Set in the App Group while the keyboard dictates, so a keyboard that died mid-dictation
    /// counts toward the hold-off at the next start.
    private static let runMarkerKey = "inKeyboardDictationRunning"
    /// The session state the app left unanswered, which no longer counts as a warm session.
    private var unansweredSession = UnansweredSession()
    /// The last dictation inserted, for Undo.
    private var lastInserted: InsertedDictation?
    /// How long a warm session has to confirm a request before the keyboard says it isn't running.
    private static let acknowledgementWindow: Duration = .milliseconds(300)

    override func loadView() {
        inputView = ClickingInputView(frame: .zero, inputViewStyle: .keyboard)
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        state.inputModeController = self
        state.face = Self.storedFace
        // iOS 27 draws 17pt of keyboard glass above the keyboard in portrait. Usually it sits above
        // the input view, outside its bounds, and nothing reports it; the layout absorbs it
        // (`KeyboardState.systemGlassAbove`). Sometimes on a device it sits inside the view as a top
        // safe-area inset instead, and the keyboard goes under it (`viewSafeAreaInsetsDidChange`).
        if #available(iOS 27, *) { state.systemGlassAbove = true }
        state.knowsMicHold = KeyboardPreference.shared?.bool(forKey: KeyboardPreference.knowsMicHold) ?? false
        wireActions()

        let host = UIHostingController(rootView: YapKeyboardView(state: state))
        host.view.backgroundColor = .clear
        // The keyboard draws its own fixed layout and pads itself for the system's glass
        // (`KeyboardState.systemTopInset`), so SwiftUI must not pad it again.
        host.safeAreaRegions = []
        host.view.translatesAutoresizingMaskIntoConstraints = false
        addChild(host)
        view.addSubview(host.view)
        let height = view.heightAnchor.constraint(equalToConstant: state.height)
        // Below required, so the system's own sizing pass never fights it.
        height.priority = .required - 1
        heightConstraint = height
        NSLayoutConstraint.activate([
            host.view.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            host.view.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            host.view.topAnchor.constraint(equalTo: view.topAnchor),
            host.view.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            height,
        ])
        host.didMove(toParent: self)
        state.decimalSeparator = Locale.current.decimalSeparator ?? "."

        observers = [
            DarwinNotificationObserver(name: DictationSignal.sessionChanged) { [weak self] in
                Task { @MainActor in
                    // Only the app posts this, so it is running and its session file is current.
                    self?.unansweredSession.appAnswered()
                    self?.syncSession()
                }
            },
            DarwinNotificationObserver(name: DictationSignal.resultPosted) { [weak self] in
                Task { @MainActor in self?.collectResult() }
            },
            DarwinNotificationObserver(name: DictationSignal.recentsChanged) { [weak self] in
                Task { @MainActor in self?.loadRecent() }
            },
        ]
    }

    /// On iOS 27 the host document is not connected yet in `viewWillAppear`: reading
    /// `needsInputModeSwitchKey` there throws inside UIKit and kills the keyboard, and the other
    /// proxy-backed reads (`hasFullAccess`, the traits, the context) share that state. Nothing reads
    /// the proxy until `viewDidAppear` or the first document callback; until then the globe key shows.
    private var documentConnected = false

    /// The stored face is set here without animation, so the host never sees two heights in one
    /// appearance.
    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        appliesLayoutInstantly = true
        state.panel = nil
        emojiSuggestionsHeld = false
        state.face = Self.storedFace
        // The keyboard may have gone away in the other orientation.
        state.orientation = orientation
        if let phone = currentPhone() { state.phone = phone }
        state.reportedTopInset = view.safeAreaInsets.top
        appliesLayoutInstantly = false
        heightConstraint?.constant = state.height
        memory.sample("appear")
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        connectDocument()
        Task { await OtherAudioPause.shared.retryResume("keyboard appeared") }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        memory.sample("disappear")
        suggestions.saveLearned()
        run.breakRun()
        // The next appearance may be in another host, whose document connects afresh. Until then
        // nothing goes into this one.
        documentConnected = false
        stopLevel()
        // The microphone never outlives the keyboard on screen, as when the screen locks. What it
        // captured is still transcribed, then handed to the next appearance (`finishHere`).
        // Off screen, iOS may suspend and reclaim the process before that finishes, which is
        // no crash, so the run's mark goes now.
        if ownDictation != nil { runMarker?.end() }
        ownDictation?.stopNow()
        Task { await OtherAudioPause.shared.releaseAny("keyboard hidden") }
        holdRewrite()
        // The next appearance reads it again on demand; until then it is memory the host may need.
        state.releaseEmoji()
        emojiGeneration += 1
    }

    /// The phone this keyboard is on, from its window's screen. The view has a window from its first
    /// layout pass, before the system first sizes the keyboard, so the first height is already the
    /// phone's.
    private func currentPhone() -> KeyGrid.Phone? {
        view.window?.windowScene.map {
            KeyGrid.Phone(screenSize: $0.screen.bounds.size, scale: $0.screen.scale, nativeScale: $0.screen.nativeScale)
        }
    }

    /// The system moves the inset as part of its own layout (appearing, rotating), so the height
    /// follows it at once rather than animating.
    override func viewSafeAreaInsetsDidChange() {
        super.viewSafeAreaInsetsDidChange()
        appliesLayoutInstantly = true
        state.reportedTopInset = view.safeAreaInsets.top
        appliesLayoutInstantly = false
    }

    override func viewWillLayoutSubviews() {
        super.viewWillLayoutSubviews()
        let phone = currentPhone() ?? state.phone
        if phone != state.phone {
            state.phone = phone
            heightConstraint?.constant = state.height
        }
        if view.bounds.width > 0, view.bounds.width != state.width || orientation != state.orientation {
            state.width = view.bounds.width
            state.orientation = orientation
            heightConstraint?.constant = state.height
        }
        guard documentConnected else { return }
        state.showsGlobeKey = needsInputModeSwitchKey
    }

    private var orientation: KeyGrid.Orientation {
        traitCollection.verticalSizeClass == .compact ? .landscape : .portrait
    }

    override func didReceiveMemoryWarning() {
        super.didReceiveMemoryWarning()
        state.suggestions = .empty
        suggestions.release()
        if state.panel != .emoji {
            state.emojiCatalog = nil
            emojiGeneration += 1
        }
        emojiSuggestionsHeld = true
        memory.sample("memory warning")
    }

    override func textDidChange(_ textInput: UITextInput?) {
        super.textDidChange(textInput)
        breakRunIfMovedElsewhere()
        connectDocument()
        holdRewriteIfFieldChanged()
    }

    override func selectionDidChange(_ textInput: UITextInput?) {
        super.selectionDidChange(textInput)
        breakRunIfMovedElsewhere()
        connectDocument()
        holdRewriteIfFieldChanged()
    }

    // MARK: Host document

    /// Reads everything that needs the host document. The first call after an appearance also
    /// resolves Full Access and catches up on the session: the extension may have been suspended or
    /// relaunched while the user was in the app, missing the Darwin notifications.
    private func connectDocument() {
        let firstRead = !documentConnected
        documentConnected = true
        state.showsGlobeKey = needsInputModeSwitchKey
        syncWithDocument()
        guard firstRead else { return }
        exchange = hasFullAccess ? DictationExchange() : nil
        state.warning = exchange == nil ? .fullAccess : nil
        if case .numbersAndPunctuation = textDocumentProxy.keyboardType { state.layer = .numbers }
        // Before loading, so the file is read under the latest reset.
        TypingSuggestions.applyLearnedWordsReset()
        typing = TypingPreferences(in: KeyboardPreference.shared)
        state.playsHaptics = typing.playsHaptics
        suggestions.load(from: self) { [weak self] in
            self?.memory.sample("suggestions loaded")
            self?.refreshTyping()
        }
        // The strip may show predictions from words a reset just dropped.
        refreshTyping()
        loadRecent()
        loadSlots()
        loadMenuPreferences()
        syncSession()
        // A result waiting now finished while the keyboard was away.
        collectResult()
        Task { state.dictatesHere = await inKeyboardReadiness().blocker == nil }
    }

    private func syncWithDocument() {
        view.overrideUserInterfaceStyle = switch textDocumentProxy.keyboardAppearance {
        case .dark: .dark
        case .light: .light
        default: .unspecified
        }
        state.fieldKeyboard = fieldKeyboard
        let traits = fieldTraits
        state.fieldIsASCIICapable = traits.isASCIICapable
        run.observe(traits)
        state.returnKey = textDocumentProxy.returnKeyType.flatMap { ReturnKeyFace.forReturnKeyType($0.rawValue) }
            ?? (state.fieldKeyboard == .url ? .go : .plain)
        refreshTyping()
    }

    // MARK: Typing

    /// After every keystroke and document change: the auto-capital and the suggestions.
    private func refreshTyping() {
        let context = documentContext
        state.returnKeyEnabled = ReturnKeyFace.isEnabled(
            enablesAutomatically: textDocumentProxy.enablesReturnKeyAutomatically == true, hasText: textDocumentProxy.hasText
        )
        TypingSuggestions.session.observe(context)
        state.shift.autoCapitalize(AutoCapitalization.shouldCapitalize(mode: autocapitalization, before: context.before))
        // In-keyboard dictation holds the microphone; the spell checker stays released until it ends.
        state.suggestions = suggestionSlots(in: context)
    }

    /// The word being typed's suggestions, or with no word being typed, the likely next words.
    private func suggestionSlots(in context: DocumentContext) -> SuggestionSlots {
        let policy = suggestionPolicy
        guard policy.allowsSuggestions, ownDictation == nil else { return .empty }
        let slots = suggestions.slots(in: context, autoApplies: documentIsEnglish, correctsSpelling: typing.autocorrects)
        guard slots.isEmpty, policy.allowsPredictions, context.selectedText.isEmpty else { return withEmoji(slots) }
        // A slot the user picked keeps its chip at a sentence start; predictions follow a word.
        let namesSlot = state.slot.map { !$0.isUntouchedDefault } ?? false
        return .predicted(suggestions.predictions(
            before: context.before, capitalization: autocapitalization, atSentenceStart: !namesSlot
        ))
    }

    /// The typed word's emoji in the last slot. The first word typed reads the catalog in the
    /// background; the slots refresh once it is in.
    private func withEmoji(_ slots: SuggestionSlots) -> SuggestionSlots {
        guard !slots.isEmpty, documentIsEnglish else { return slots }
        guard let catalog = state.emojiCatalog else {
            if !emojiSuggestionsHeld { loadEmojiInBackground() }
            return slots
        }
        let emoji = catalog.suggestion(for: slots.typed)
        return slots.offering(emoji: emoji, as: emoji.map(state.glyph(for:)))
    }

    private static var emojiFile: URL? { Bundle.main.url(forResource: "emoji-en", withExtension: "tsv") }

    private static var supportedEmoji: EmojiVersion {
        EmojiVersion.supported(byIOS: ProcessInfo.processInfo.operatingSystemVersion)
    }

    private func loadEmojiInBackground() {
        guard !loadingEmoji, let file = Self.emojiFile else { return }
        loadingEmoji = true
        let supported = Self.supportedEmoji
        let generation = emojiGeneration
        Task.detached(priority: .utility) {
            let catalog = EmojiCatalog(contentsOf: file, supported: supported)
            await MainActor.run {
                self.loadingEmoji = false
                // Released while it was read (hidden, or a memory warning): it stays released.
                guard generation == self.emojiGeneration, self.view.window != nil, !self.emojiSuggestionsHeld,
                      self.state.emojiCatalog == nil, let catalog
                else { return }
                self.state.emojiCatalog = catalog
                self.memory.sample("emoji loaded")
                self.refreshTyping()
            }
        }
    }

    /// What the emoji panel shows: the catalog, read now if a keyword lookup hasn't already, and
    /// the user's frequently used and tones.
    private func openEmoji() {
        if state.emojiCatalog == nil, let file = Self.emojiFile {
            state.emojiCatalog = EmojiCatalog(contentsOf: file, supported: Self.supportedEmoji)
            memory.sample("emoji loaded")
        }
        state.emojiRecents = emojiUsage.recents.glyphs
        state.emojiTones = emojiUsage.tones
    }

    /// An emoji goes in as a key's character would, and counts as used.
    private func typeEmoji(_ glyph: String) {
        edits += 1
        type(.character(glyph), alternate: glyph)
        countEmojiUse(glyph)
    }

    private func countEmojiUse(_ glyph: String) {
        var recents = emojiUsage.recents
        recents.use(glyph)
        emojiUsage.recents = recents
    }

    private func learn(_ example: PhraseExample?) {
        guard let example, hasFullAccess, suggestionPolicy.allowsLearning else { return }
        suggestions.learn(example)
    }

    /// Space or return closed a token. A text replacement that put in several words isn't one
    /// word the user typed, so it ends the run instead of being learned.
    private func closeToken(after correction: AutocorrectSession.Correction?) {
        if let correction, correction.corrected.contains(where: \.isWhitespace) {
            run.breakRun()
        } else {
            learn(run.ended(tokenBeforeCursor))
        }
    }

    /// The document's text since the last whitespace before the cursor: the token a space closes.
    private var tokenBeforeCursor: String {
        Self.lastToken(of: textDocumentProxy.documentContextBeforeInput ?? "")
    }

    private static func lastToken(of text: String) -> String {
        String(text.reversed().prefix(while: { !$0.isWhitespace }).reversed())
    }

    private func breakRunIfMovedElsewhere() {
        guard documentConnected, textDocumentProxy.documentContextBeforeInput != afterOwnEdit else { return }
        run.breakRun()
    }

    private func noteOwnEdit() {
        afterOwnEdit = textDocumentProxy.documentContextBeforeInput
    }

    /// The host field's language, when it names one. Autocorrect only applies English corrections.
    private var documentIsEnglish: Bool {
        textDocumentProxy.documentInputMode?.primaryLanguage.map { $0.hasPrefix("en") } ?? true
    }

    private var autocapitalization: AutoCapitalization.Mode {
        switch textDocumentProxy.autocapitalizationType ?? .sentences {
        case .none: .none
        case .words: .words
        case .allCharacters: .allCharacters
        default: .sentences
        }
    }

    private var fieldKeyboard: FieldTraits.Keyboard {
        switch textDocumentProxy.keyboardType {
        case .URL: .url
        case .webSearch: .webSearch
        case .emailAddress: .email
        case .numberPad, .asciiCapableNumberPad: .numberPad
        case .decimalPad: .decimalPad
        default: .other
        }
    }

    private var suggestionPolicy: SuggestionPolicy { SuggestionPolicy(fieldTraits) }

    private var fieldTraits: FieldTraits {
        let proxy = textDocumentProxy
        return FieldTraits(
            contentType: (proxy.textContentType ?? nil).map { FieldTraits.ContentType(rawValue: $0.rawValue) },
            keyboard: fieldKeyboard,
            isSecureTextEntry: proxy.isSecureTextEntry == true,
            autocorrectionDisabled: proxy.autocorrectionType == .no,
            spellCheckingDisabled: proxy.spellCheckingType == .no,
            predictionDisabled: proxy.inlinePredictionType == .no,
            isASCIICapable: proxy.keyboardType == .asciiCapable
        )
    }

    private func type(_ key: KeyGrid.Key, alternate: String?) {
        switch key {
        case .shift, .layer, .delete: break
        default: TypingSuggestions.session.settle()
        }
        var correction: AutocorrectSession.Correction?
        switch key {
        case let .character(character):
            state.typed()
            let text = alternate ?? state.displayed(character)
            correction = autocorrect(endingWith: text)
            if let correction, correction.corrected.contains(where: \.isWhitespace) { run.breakRun() }
            run.typed(text, before: textDocumentProxy.documentContextBeforeInput ?? "")
            textDocumentProxy.insertText(text)
            state.shift.typedCharacter()
            state.layer = TypingRules.layer(after: text, on: state.layer)
            lastSpace = nil
        case .space:
            state.typed()
            correction = autocorrect(endingWith: " ")
            closeToken(after: correction)
            let before = textDocumentProxy.documentContextBeforeInput ?? ""
            if TypingRules.doubleSpaceMakesPeriod(before: before, sinceLastSpace: lastSpace.map { Date().timeIntervalSince($0) }) {
                textDocumentProxy.deleteBackward()
                textDocumentProxy.insertText(". ")
                run.endedSentence()
                lastSpace = nil
            } else {
                textDocumentProxy.insertText(" ")
                lastSpace = Date()
            }
            state.layer = TypingRules.layer(after: " ", on: state.layer)
        case .return:
            guard state.returnKeyEnabled else { return }
            state.typed()
            correction = autocorrect(endingWith: "\n")
            closeToken(after: correction)
            run.endedSentence()
            textDocumentProxy.insertText("\n")
            lastSpace = nil
        case .shift:
            state.shift.tap(at: Date())
            return
        case let .layer(target):
            state.layer = target
            return
        case .delete:
            delete(.character)
            return
        case .globe:
            advanceToNextInputMode()
            return
        case .emoji:
            state.openEmoji()
            return
        }
        if let correction { TypingSuggestions.session.corrected(correction, now: documentContext) }
        noteOwnEdit()
        refreshTyping()
    }

    /// Space, return or punctuation after a confidently misspelled word puts the correction in
    /// first, if the marked correction is on show and the cursor is still at the end of the word.
    private func autocorrect(endingWith separator: String) -> AutocorrectSession.Correction? {
        let typed = state.suggestions.typed
        guard AutocorrectSession.endsWord(separator), state.strip.lane == .suggestions,
              let corrected = state.suggestions.autocorrection,
              let edit = WordReplacement.plan(replacing: typed, with: corrected, in: documentContext)
        else { return nil }
        apply(edit)
        return AutocorrectSession.Correction(typed: typed, corrected: corrected, separator: separator)
    }

    /// A first backspace after a correction deletes its separator as usual; the strip then offers
    /// the word as typed.
    private func delete(_ unit: DeleteRepeat.Unit) {
        state.typed()
        lastSpace = nil
        let before = documentContext
        defer {
            TypingSuggestions.session.backspaced(from: before, to: documentContext)
            noteOwnEdit()
            refreshTyping()
        }
        switch unit {
        case .character:
            run.deletedBackward()
            textDocumentProxy.deleteBackward()
        case .word:
            run.breakRun()
            let count = TypingRules.wordDeletionLength(before: textDocumentProxy.documentContextBeforeInput ?? "")
            for _ in 0..<max(count, 1) { textDocumentProxy.deleteBackward() }
        }
    }

    /// The typed word stays as typed with a space after it, the original undoes a correction, and
    /// any other slot replaces the word. Nothing is touched if the cursor has left the word the
    /// suggestions were made for.
    private func pick(_ slot: SuggestionSlots.Slot) {
        let typed = state.suggestions.typed
        let before = textDocumentProxy.documentContextBeforeInput ?? ""
        let edit: WordEdit? = switch slot.kind {
        case .original: TypingSuggestions.session.revert(at: documentContext)
        case .typed, .candidate, .emoji: WordReplacement.plan(replacing: typed, with: slot.text + " ", in: documentContext)
        case .prediction: WordEdit(deleteCount: 0, insert: NextWordPredictor.insertion(of: slot.text, before: before))
        }
        TypingSuggestions.session.settle()
        if let edit {
            if slot.isTyped { suggestions.keep(slot.text) }
            apply(edit)
        }
        switch slot.kind {
        case .original:
            run.breakRun()
        case .emoji:
            run.breakRun()
            countEmojiUse(slot.text)
        case .candidate where slot.text.contains(where: \.isWhitespace):
            run.breakRun()
        case .typed, .candidate:
            learn(run.ended(slot.text))
        case .prediction:
            // After "Hi." the insertion starts with a space, which first closes "Hi.".
            let spaced = NextWordPredictor.spaceNeeded(before: before).isEmpty ? before : before + " "
            if spaced != before { learn(run.ended(Self.lastToken(of: before))) }
            run.typed(slot.text, before: spaced)
            learn(run.ended(slot.text))
        }
        lastSpace = nil
        noteOwnEdit()
        refreshTyping()
    }

    private var documentContext: DocumentContext {
        DocumentContext(
            before: textDocumentProxy.documentContextBeforeInput ?? "",
            after: textDocumentProxy.documentContextAfterInput ?? "",
            selectedText: textDocumentProxy.selectedText ?? ""
        )
    }

    private func apply(_ edit: WordEdit) {
        for _ in 0..<edit.deleteCount { textDocumentProxy.deleteBackward() }
        textDocumentProxy.insertText(edit.insert)
    }

    private func wireActions() {
        state.onDictate = { [weak self] in self?.dictate() }
        state.onStop = { [weak self] in self?.stop() }
        state.onDiscard = { [weak self] in self?.discard() }
        state.onEndSession = { [weak self] in self?.endSession() }
        state.onUndo = { [weak self] in self?.undo() }
        state.onInsertRecent = { [weak self] item in self?.insert(item.text) }
        state.onFailureAction = { [weak self] action in self?.perform(action) }
        state.onKey = { [weak self] key, alternate in
            guard let self, !state.typeIntoEmojiSearch(key, alternate: alternate) else { return }
            edits += 1
            type(key, alternate: alternate)
        }
        state.onDelete = { [weak self] unit in
            guard let self, !state.typeIntoEmojiSearch(.delete, alternate: nil) else { return }
            edits += 1
            delete(unit)
        }
        state.onOpenEmoji = { [weak self] in self?.openEmoji() }
        state.onTypingResumed = { [weak self] in self?.refreshTyping() }
        state.onInsertEmoji = { [weak self] glyph in self?.typeEmoji(glyph) }
        state.onChooseTone = { [weak self] glyph, emoji in
            guard let self else { return }
            var tones = emojiUsage.tones
            tones.choose(glyph, of: emoji)
            emojiUsage.tones = tones
            state.emojiTones = tones
        }
        state.onMoveCursor = { [weak self] offset in
            guard self?.state.isSearchingEmoji == false else { return }
            self?.edits += 1
            TypingSuggestions.session.settle()
            self?.run.breakRun()
            self?.textDocumentProxy.adjustTextPosition(byCharacterOffset: offset)
        }
        state.onTrackpadEnd = { [weak self] in self?.refreshTyping() }
        state.onSuggestion = { [weak self] slot in
            self?.edits += 1
            self?.pick(slot)
        }
        state.onRedo = { [weak self] in self?.redo() }
        state.onInsertRescued = { [weak self] in
            guard let self, let rescued = state.rescued else { return }
            state.rescued = nil
            let pending = rescuedRewrite
            rescuedRewrite = nil
            if let pending, pending.rewritesOnInsert(of: rescued.text, fieldNowPrivate: suggestionPolicy.isPrivateField) {
                startRewrite(pending)
            } else {
                insert(rescued.text, notice: rescued.notice)
            }
        }
        state.onSelectSlot = { [weak self] id in
            KeyboardPreference.shared?.set(id, forKey: KeyboardPreference.dictationSlot)
            self?.loadSlots()
        }
        state.onSkipRewrite = { [weak self] in
            guard let self, let rewrite else { return }
            rewrite.task.cancel()
            self.rewrite = nil
            insert(rewrite.input.polished)
            remember(rewrite.input, ai: .skipped)
        }
        state.onLearnedMicHold = {
            KeyboardPreference.shared?.set(true, forKey: KeyboardPreference.knowsMicHold)
        }
        state.onOpenApp = { [weak self] in
            guard let self, let url = URL(string: "\(DictationRequest.scheme)://") else { return }
            state.panel = nil
            HostAppOpener.open(url, from: self)
        }
        state.onStartSession = { [weak self] in
            guard let self else { return }
            state.panel = nil
            // A refusal comes back as this request's failure, shown in the strip like a dictation's.
            let request = DictationRequest()
            writePending(request, startedPrivate: suggestionPolicy.isPrivateField, opensApp: true)
            HostAppOpener.open(KeyboardLink.ready(request).url, from: self)
        }
        state.onSetSessionLength = { [weak self] length in
            KeyboardPreference.shared?.set(length.rawValue, forKey: KeyboardPreference.sessionLength)
            self?.loadMenuPreferences()
        }
        state.onSetDictatesInKeyboard = { [weak self] isOn in
            KeyboardPreference.shared?.set(isOn, forKey: KeyboardPreference.dictatesInKeyboard)
            guard let self else { return }
            loadMenuPreferences()
            Task { self.state.dictatesHere = await self.inKeyboardReadiness().blocker == nil }
        }
        state.onOpenSettings = { [weak self] in
            guard let self, let url = URL(string: UIApplication.openSettingsURLString) else { return }
            HostAppOpener.open(url, from: self)
        }
        state.onPause = { DarwinNotificationObserver.post(DictationSignal.pauseToggleRequested) }
        state.onFaceChange = { face in Self.storedFace = face }
        state.onLayoutChange = { [weak self] in self?.animateHeight() }
    }

    // MARK: Face

    /// The face lives in the App Group, so it follows the keyboard into every app; without Full
    /// Access the App Group is unreachable and the keyboard's own defaults hold it.
    private static var storedFace: KeyboardFace {
        get {
            let stored = KeyboardPreference.shared?.string(forKey: KeyboardPreference.keyboardFace)
                ?? UserDefaults.standard.string(forKey: KeyboardPreference.keyboardFace)
            return stored.flatMap(KeyboardFace.init) ?? .typing
        }
        set {
            KeyboardPreference.shared?.set(newValue.rawValue, forKey: KeyboardPreference.keyboardFace)
            UserDefaults.standard.set(newValue.rawValue, forKey: KeyboardPreference.keyboardFace)
        }
    }

    /// A face or panel change moves the keyboard's height through its constraint, over 0.25s.
    private func animateHeight() {
        guard let heightConstraint, heightConstraint.constant != state.height else { return }
        heightConstraint.constant = state.height
        guard view.window != nil, !appliesLayoutInstantly else { return }
        UIView.animate(withDuration: 0.25, delay: 0, options: [.curveEaseInOut, .beginFromCurrentState]) {
            self.view.superview?.layoutIfNeeded()
            self.view.layoutIfNeeded()
        }
    }

    // MARK: Route table

    private func dictate() {
        // A tap means the keyboard is on screen, so the document is connected.
        if !documentConnected { connectDocument() }
        guard let exchange else {
            state.warning = .fullAccess
            state.play(.failed)
            return
        }
        guard acknowledgement == nil, ownDictation == nil, rewrite == nil, !isRouting else { return }
        let startedPrivate = suggestionPolicy.isPrivateField
        isRouting = true
        Task { @MainActor in
            let session = unansweredSession.live(exchange.session.read())
            let warm = if case .ready = session { true } else { false }
            if !warm { countUnfinishedDictation() }
            let readiness = warm ? InKeyboardReadiness.unknown : await inKeyboardReadiness()
            isRouting = false
            state.dictatesHere = readiness.blocker == nil
            switch DictationRoute.decide(warmSessionReady: warm, inKeyboard: readiness) {
            case .warmSession: dictateThroughSession(exchange, startedPrivate: startedPrivate)
            case .inKeyboard: dictateHere(startedPrivate: startedPrivate)
            case let .cannotDictateHere(blocker): state.phase = .failed(.cannotDictateHere(blocker))
            case .openApp:
                let request = DictationRequest()
                writePending(request, startedPrivate: startedPrivate, opensApp: true)
                dictateInApp(request)
            }
        }
    }

    /// The request and whether its field was private, which the result is held to wherever it
    /// goes in, even after the keyboard relaunches.
    private func writePending(_ request: DictationRequest, startedPrivate: Bool, opensApp: Bool) {
        try? exchange?.origin.write(origin(of: request.id, startedPrivate: startedPrivate, opensApp: opensApp))
        try? exchange?.pendingRequest.write(request.id)
    }

    private func origin(of requestID: UUID, startedPrivate: Bool, opensApp: Bool? = nil) -> DictationOrigin {
        DictationOrigin(
            requestID: requestID, startedInPrivateField: startedPrivate,
            document: fingerprint, opensApp: opensApp
        )
    }

    private var fingerprint: DocumentFingerprint {
        DocumentFingerprint(ProxyDocument(proxy: textDocumentProxy), traits: InputTraits(textDocumentProxy))
    }

    private func dictateThroughSession(_ exchange: DictationExchange, startedPrivate: Bool) {
        state.source = .app
        state.liveText = LiveText()
        let request = DictationRequest()
        let sessionAtTap = exchange.session.read()
        writePending(request, startedPrivate: startedPrivate, opensApp: false)
        acknowledgement = Task { @MainActor [weak self] in
            // The keyboard pauses other audio, since YapStack in the background can't.
            await OtherAudioPause.shared.begin(request.id, for: .app)
            DarwinNotificationObserver.post(DictationSignal.startRequested)
            try? await Task.sleep(for: Self.acknowledgementWindow)
            guard !Task.isCancelled, let self else { return }
            acknowledgement = nil
            exchange.pendingRequest.clear()
            state.phase = .failed(.appNotRunning)
            // A killed app leaves its Ready behind. Until the app says otherwise, the next tap
            // picks its route as if there were no session; the file stays, in case the app is
            // only slow.
            unansweredSession.markUnanswered(sessionAtTap)
            updateAvailability(nil)
            await OtherAudioPause.shared.release(request.id, "app not running")
        }
    }

    // MARK: Dictating in the keyboard

    private func inKeyboardReadiness() async -> InKeyboardReadiness {
        let defaults = KeyboardPreference.shared
        var readiness = InKeyboardReadiness.unknown
        readiness.isEnabled = KeyboardPreference.dictatesInKeyboard(in: defaults)
        readiness.hasFullAccess = exchange != nil
        readiness.microphoneGranted = AVAudioApplication.shared.recordPermission == .granted
            || defaults?.bool(forKey: KeyboardPreference.microphoneGranted) == true
        readiness.availableMemory = UInt64(os_proc_available_memory())
        readiness.isHeldOff = FailureHoldOff.load(from: .standard, key: Self.holdOffKey).isHeldOff()
        guard readiness.isEnabled, readiness.hasFullAccess else { return readiness }
        let availability = await KeyboardTranscriber.availability()
        readiness.recognizerAvailable = availability.recognizerAvailable
        readiness.speechAssetInstalled = availability.assetInstalled
        return readiness
    }

    private var runMarker: UnfinishedRunMarker? {
        KeyboardPreference.shared.map { UnfinishedRunMarker(defaults: $0, key: Self.runMarkerKey) }
    }

    /// A dictation another keyboard process started and never ended: the keyboard died during it,
    /// which counts as a failure from when it started.
    private func countUnfinishedDictation() {
        guard let stale = runMarker?.takeStale() else { return }
        var holdOff = FailureHoldOff.load(from: .standard, key: Self.holdOffKey)
        holdOff.recordFailure(at: stale.startedAt)
        holdOff.save(to: .standard, key: Self.holdOffKey)
    }

    private func dictateHere(startedPrivate: Bool) {
        suggestions.release()
        memory.sample("dictation start")
        guard let inbox = SealedAudioInbox.keyboardCaptures() else {
            state.warning = .fullAccess
            return
        }
        let dictation = InKeyboardDictation(inbox: startedPrivate ? nil : inbox)
        let origin = origin(of: UUID(), startedPrivate: startedPrivate)
        dictation.onStarted = { [weak self] in
            guard let self, state.phase == .starting else { return }
            state.phase = .listening(startedAt: Date())
        }
        dictation.onLevel = { [weak self] in self?.state.appendLevel($0) }
        dictation.onText = { [weak self] in self?.state.liveText = $0 }
        dictation.onFinishing = { [weak self] in
            guard let self, case .listening = state.phase else { return }
            state.phase = .finishing(elapsed: elapsed)
        }
        ownDictation = dictation
        runMarker?.begin()
        state.source = .keyboard
        state.liveText = LiveText()
        state.clearLevels()
        state.phase = .starting
        Task { @MainActor in
            let outcome = await dictation.run(in: view)
            memory.sample("dictation end")
            ownDictation = nil
            finishHere(outcome, of: dictation, origin: origin)
        }
    }

    private func finishHere(_ outcome: InKeyboardOutcome, of dictation: InKeyboardDictation, origin: DictationOrigin) {
        runMarker?.end()
        var holdOff = FailureHoldOff.load(from: .standard, key: Self.holdOffKey)
        defer { holdOff.save(to: .standard, key: Self.holdOffKey) }
        holdOff.record(outcome)
        state.liveText = LiveText()
        guard documentConnected else {
            // iOS can bring this same controller back, so its bar can't stay mid-dictation. The
            // result shows when a document connects (`collectResult`).
            state.phase = .idle
            handOff(outcome, of: dictation, from: origin)
            return
        }
        switch outcome {
        case let .text(text, duration):
            dictation.discardCapture()
            deliver(text, duration: duration, startedPrivate: origin.startedInPrivateField)
        case .noSpeech:
            state.phase = .failed(.dictation(.transcription(.noSpeech, audio: .nothingToSave)))
        case .noWords:
            state.phase = .failed(Self.noWordsFailure(origin))
        case let .failed(failure):
            state.phase = .failed(.inKeyboard(failure, audioSaved: !origin.startedInPrivateField))
        case .discarded:
            if state.phase != .idle { state.phase = .idle }
        }
    }

    /// iOS builds a new controller for each appearance, in the same process, so the one that
    /// started a dictation can be gone when it ends. Its text goes through the App Group like the
    /// app's results; what the App Group couldn't take, and a failure's reason, show on the next
    /// appearance.
    private static var resultWhileAway: AwayResult?
    /// Deletes the sealed audio of words held in `resultWhileAway` once they are placed.
    private static var discardHeldCapture: (() -> Void)?
    /// In the keyboard's own defaults, which don't depend on the App Group: the request whose words
    /// are held only in memory. If the process ends first, the next one says they were lost.
    private static let heldWordsKey = "inKeyboardHeldWords"

    private func handOff(_ outcome: InKeyboardOutcome, of dictation: InKeyboardDictation, from origin: DictationOrigin) {
        var handedOff = false
        let away = AwayResult.of(outcome, from: origin) { text, duration in
            handedOff = (try? exchange?.handOff(.transcribed(text, duration: duration), from: origin)) != nil
            return handedOff
        }
        if handedOff { dictation.discardCapture() }
        if let away {
            Self.resultWhileAway = away
            // Held words keep their audio sealed for the app until they're placed.
            let record = away.record()
            Self.discardHeldCapture = record == nil ? nil : dictation.captureDiscarder
            Self.saveHeldWords(record)
        }
        guard handedOff || away != nil else { return }
        DarwinNotificationObserver.post(DictationSignal.resultPosted)
    }

    private static func saveHeldWords(_ record: HeldWordsRecord?) {
        if let record, let data = try? JSONEncoder().encode(record) {
            UserDefaults.standard.set(data, forKey: heldWordsKey)
        } else {
            UserDefaults.standard.removeObject(forKey: heldWordsKey)
        }
    }

    /// What to show for words a keyboard process that has since ended was holding (`heldWordsKey`).
    /// Nil while this process still holds them; a record too old to show is cleared all the same.
    private static func takeLostWords() -> AwayResult? {
        guard resultWhileAway == nil, let data = UserDefaults.standard.data(forKey: heldWordsKey) else { return nil }
        UserDefaults.standard.removeObject(forKey: heldWordsKey)
        return (try? JSONDecoder().decode(HeldWordsRecord.self, from: data)).flatMap { AwayResult.lost($0) }
    }

    /// Sound the recognizer found no words in. Its audio is saved unless the field was private.
    private static func noWordsFailure(_ origin: DictationOrigin) -> KeyboardFailure {
        .dictation(.transcription(.noSpeech, audio: origin.startedInPrivateField ? .nothingToSave : .saved))
    }

    private func dictateInApp(_ request: DictationRequest) {
        state.phase = .opening
        HostAppOpener.open(request.url, from: self)
    }

    private func stop() {
        if let ownDictation {
            state.phase = .finishing(elapsed: elapsed)
            ownDictation.stop()
            return
        }
        DarwinNotificationObserver.post(DictationSignal.stopRequested)
        state.phase = .finishing(elapsed: elapsed)
        stopLevel()
        // The app's `.finishing` releases the hold; this covers an app that doesn't answer.
        if let pending = exchange?.pendingRequest.read() {
            Task {
                try? await Task.sleep(for: Self.stopReleaseFallback)
                await OtherAudioPause.shared.release(pending, "stop, app silent")
            }
        }
    }

    /// Discard never confirms: dictation is short.
    private func discard() {
        if let ownDictation {
            ownDictation.discard()
            state.phase = .idle
            return
        }
        DarwinNotificationObserver.post(DictationSignal.discardRequested)
        if let pending = exchange?.pendingRequest.read() {
            Task { await OtherAudioPause.shared.release(pending, "discard") }
        }
        exchange?.pendingRequest.clear()
        state.phase = .idle
        stopLevel()
    }

    private func perform(_ action: KeyboardFailure.Action) {
        switch action {
        case .dictateInApp:
            let request = DictationRequest()
            writePending(request, startedPrivate: suggestionPolicy.isPrivateField, opensApp: true)
            dictateInApp(request)
        case .openApp:
            if let url = URL(string: "\(DictationRequest.scheme)://") { HostAppOpener.open(url, from: self) }
            state.phase = .idle
        case .retry:
            state.phase = .idle
            dictate()
        }
    }

    /// Ends the warm session from the keyboard. The app confirms by clearing the session file.
    private func endSession() {
        DarwinNotificationObserver.post(DictationSignal.endRequested)
        // The app clears the session when it ends it. If the app is gone, the file would keep
        // the keyboard showing Ready, so End clears it too.
        exchange?.session.clear()
        state.availability = .cold
    }

    /// Follows the app's session file: whether a session is ready, and the request this keyboard owns.
    private func syncSession() {
        guard let exchange else {
            state.availability = .cold
            return
        }
        let session = unansweredSession.live(exchange.session.read())
        updateAvailability(session)
        guard let pending = exchange.pendingRequest.read() else { return }
        guard session?.requestID == pending else {
            if session != nil, case .finishing = state.phase {
                // The app posts before it moves on, so the result is in the mailbox if it was written.
                // Only a connected document can take it; otherwise the next appearance checks again.
                guard documentConnected else { return }
                collectResult()
            }
            // The session ended under a live dictation, from the island or by timing out, or moved
            // on from a finished one whose result never arrived.
            if let next = state.phase.afterSessionLeftRequest(session, pending: pending, undelivered: exchange.undelivered.read()) {
                exchange.pendingRequest.clear()
                state.phase = next
                stopLevel()
                Task { await OtherAudioPause.shared.release(pending, "session moved on") }
            }
            return
        }
        acknowledgement?.cancel()
        acknowledgement = nil
        switch session {
        case .starting:
            state.phase = .starting
        case let .dictating(_, startedAt):
            state.phase = .listening(startedAt: startedAt)
            startLevel()
        case let .paused(_, elapsed):
            state.phase = .paused(elapsed: elapsed)
            stopLevel()
        case .finishing:
            // Stopped here, or from the Live Activity.
            Task { await OtherAudioPause.shared.release(pending, "finishing") }
            if case .finishing = state.phase { break }
            state.phase = .finishing(elapsed: elapsed)
            stopLevel()
        case .ready, nil:
            break
        }
    }

    private func updateAvailability(_ session: DictationSessionState?) {
        state.availability = DictationAvailability(session)
        availabilityExpiry?.cancel()
        guard case let .ready(until?) = state.availability else { return }
        availabilityExpiry = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(max(0, until.timeIntervalSinceNow) + 1))
            guard !Task.isCancelled else { return }
            self?.syncSession()
        }
    }

    private var elapsed: TimeInterval {
        switch state.phase {
        case let .listening(startedAt): Date().timeIntervalSince(startedAt)
        case let .paused(elapsed), let .finishing(elapsed): elapsed
        default: 0
        }
    }

    /// Takes the pending result once. Its text goes in where the dictation started if the field
    /// is as it was (`DictationOrigin.insertsInPlace`); otherwise it waits in the strip, since the
    /// keyboard may be in another field or app.
    private func collectResult() {
        guard documentConnected else { return }
        if let lost = Self.takeLostWords() { Self.resultWhileAway = lost }
        if let away = Self.resultWhileAway {
            Self.resultWhileAway = nil
            switch away {
            case let .words(text, duration, origin):
                placeHeld(text, duration: duration, origin: origin)
            case let .failure(failure):
                state.phase = .failed(failure)
            }
        }
        guard
            let exchange,
            let pending = exchange.pendingRequest.read(),
            let result = exchange.mailbox.take(requestID: pending)
        else { return }
        exchange.pendingRequest.clear()
        // A refusal can come before the window closes, and then says more than "not running".
        acknowledgement?.cancel()
        acknowledgement = nil
        Task { await OtherAudioPause.shared.release(pending, "result") }
        let origin = exchange.origin.read()
        let startedPrivate = DictationOrigin.startedInPrivateField(pending, stored: origin)
        let inPlace = DictationOrigin.insertsInPlace(pending, stored: origin, document: fingerprint)
        stopLevel()
        switch result.outcome {
        case let .transcribed(text, duration):
            place(text, duration: duration, startedPrivate: startedPrivate, inPlace: inPlace)
        case let .failed(failure):
            state.phase = .failed(.dictation(failure))
        }
    }

    /// Words the App Group couldn't take from this keyboard's own dictation, placed like a result
    /// from the mailbox. Their audio goes once they are.
    private func placeHeld(_ text: String, duration: TimeInterval, origin: DictationOrigin) {
        Self.saveHeldWords(nil)
        // A hand-off that failed partway can leave its request pending with no result.
        if exchange?.pendingRequest.read() == origin.requestID { exchange?.pendingRequest.clear() }
        place(
            text, duration: duration, startedPrivate: origin.startedInPrivateField,
            inPlace: DictationOrigin.insertsInPlace(origin.requestID, stored: origin, document: fingerprint)
        )
        Self.discardHeldCapture?()
        Self.discardHeldCapture = nil
    }

    /// Text goes in where the dictation started if the field is as it was; otherwise it waits in the strip.
    private func place(_ text: String, duration: TimeInterval?, startedPrivate: Bool, inPlace: Bool) {
        if !inPlace {
            // Polish is instant and local. The slot's rewrite runs when the user taps Insert,
            // into whatever field is open then.
            state.phase = .idle
            let settings = SlotSettings.load()
            if let slot = settings.current {
                if let polished = pipeline.polish(text, slot: slot, words: settings.words) {
                    state.rescued = RescuedDictation(text: polished)
                    let input = RewriteInput(
                        raw: text, polished: polished, slot: slot, config: settings.config, startedInPrivateField: startedPrivate,
                        duration: duration
                    )
                    rescuedRewrite = input
                    remember(input, ai: .skipped)
                }
            } else {
                state.rescued = RescuedDictation(text: text)
            }
        } else {
            deliver(text, duration: duration, startedPrivate: startedPrivate)
        }
        loadRecent()
    }

    // MARK: Slots

    private func loadSlots() {
        guard exchange != nil else {
            state.slots = []
            return
        }
        let settings = SlotSettings.load()
        state.slots = settings.options
        state.slotID = settings.current?.id
    }

    /// Applies the chosen slot to a dictation's text: its style and personal words, then its AI
    /// rewrite if it has one. A rewrite that fails or can't run leaves the polished text, inserted
    /// with the reason; nothing else is tried.
    private func deliver(_ raw: String, duration: TimeInterval?, startedPrivate: Bool) {
        let settings = SlotSettings.load()
        state.slots = settings.options
        state.slotID = settings.current?.id
        guard let slot = settings.current else {
            insert(raw)
            return
        }
        guard let polished = pipeline.polish(raw, slot: slot, words: settings.words) else {
            state.phase = .failed(.dictation(.transcription(.noSpeech, audio: .nothingToSave)))
            return
        }
        let input = RewriteInput(
            raw: raw, polished: polished, slot: slot, config: settings.config, startedInPrivateField: startedPrivate,
            duration: duration
        )
        guard input.mayRewrite(fieldNowPrivate: suggestionPolicy.isPrivateField) else {
            insert(polished)
            remember(input, ai: .off)
            return
        }
        startRewrite(input)
    }

    /// Runs the slot's rewrite. The result goes in only if the user didn't type, move the cursor
    /// or switch fields meanwhile; otherwise it waits in the strip.
    private func startRewrite(_ input: RewriteInput) {
        guard input.mayRewrite(fieldNowPrivate: suggestionPolicy.isPrivateField) else {
            insert(input.polished)
            return
        }
        stopLevel()
        state.phase = .rewriting(provider: pipeline.rewriteTarget(input.slot, config: input.config)?.label ?? input.slot.name)
        memory.sample("rewrite start")
        let token = UUID()
        let snapshot = DocumentSnapshot(ProxyDocument(proxy: textDocumentProxy), edits: edits)
        let task = Task { @MainActor [weak self] in
            guard let self else { return }
            let result = await pipeline.rewrite(input)
            guard !Task.isCancelled, rewrite?.token == token else { return }
            rewrite = nil
            memory.sample("rewrite end")
            if snapshot.allowsInsert(into: ProxyDocument(proxy: textDocumentProxy), edits: edits, fieldNowPrivate: suggestionPolicy.isPrivateField) {
                insert(result.text, notice: AINotice(result.ai))
            } else {
                state.phase = .idle
                state.rescued = RescuedDictation(text: result.text, notice: AINotice(result.ai))
            }
            remember(input, ai: result.ai)
        }
        rewrite = PendingRewrite(token: token, task: task, input: input, snapshot: snapshot)
    }

    /// The document is going away or changed under the rewrite: the polished text waits in the
    /// strip, and Insert runs the rewrite again in whatever field is open then.
    private func holdRewrite() {
        guard let rewrite else { return }
        rewrite.task.cancel()
        self.rewrite = nil
        state.phase = .idle
        state.rescued = RescuedDictation(text: rewrite.input.polished)
        rescuedRewrite = rewrite.input
        remember(rewrite.input, ai: .skipped)
    }

    /// Hands the dictation to the app for the library's history, and puts it in Recents now rather
    /// than when the app next opens. A dictation keeps its id and time when it waits in the strip
    /// and is rewritten later, so it is still one row and one Recents entry. Private fields leave
    /// no record (`DictationRecord` refuses them).
    private func remember(_ input: RewriteInput, ai: AIStep) {
        guard let record = DictationRecord(input, ai: ai, fieldNowPrivate: suggestionPolicy.isPrivateField) else { return }
        try? DictationOutbox.shared()?.post(record)
        try? exchange?.rememberOrReplace(record.output, createdAt: record.createdAt)
        loadRecent()
        DarwinNotificationObserver.post(DictationSignal.dictationRecorded)
    }

    /// Any document change while a rewrite runs counts as an edit, so a short context that
    /// happens to match after a tap elsewhere can't let it in; another field holds it at once.
    private func holdRewriteIfFieldChanged() {
        guard let rewrite else { return }
        edits += 1
        if !rewrite.snapshot.isSameField(as: ProxyDocument(proxy: textDocumentProxy)) { holdRewrite() }
    }

    // MARK: Insertion

    /// Every route trims its text, so a space goes first when the cursor follows a word or
    /// punctuation (`DictationInsertion`).
    private func insert(_ text: String, notice: AINotice? = nil) {
        TypingSuggestions.session.settle()
        run.breakRun()
        let insertion = DictationInsertion(
            text, before: textDocumentProxy.documentContextBeforeInput ?? "", separatesWords: !suggestionPolicy.isURLOrEmail
        )
        textDocumentProxy.insertText(insertion.inserted)
        lastInserted = InsertedDictation(insertion, document: textDocumentProxy.documentIdentifier, edits: edits)
        state.aiNotice = notice
        state.phase = .inserted(text: text)
        dismissReceipt(after: Self.receiptDuration)
        refreshTyping()
    }

    /// How long "N words · Undo" stays when nothing is typed.
    private static let receiptDuration: Duration = .seconds(6)

    /// Deletes only what this keyboard inserted, its leading space included. Once the user has
    /// typed, moved or switched fields since (`InsertedDictation.mayUndo`), the text stays.
    private func undo() {
        guard case let .inserted(text) = state.phase else { return }
        guard let lastInserted, lastInserted.insertion.text == text, lastInserted.mayUndo(
            before: textDocumentProxy.documentContextBeforeInput, document: textDocumentProxy.documentIdentifier, edits: edits
        ) else {
            state.phase = .kept
            dismissReceipt(after: .seconds(3))
            return
        }
        self.lastInserted = nil
        for _ in lastInserted.insertion.inserted { textDocumentProxy.deleteBackward() }
        state.play(.undone)
        state.phase = .undone(text: text)
        dismissReceipt(after: Self.receiptDuration)
        refreshTyping()
    }

    private func redo() {
        guard case let .undone(text) = state.phase else { return }
        insert(text)
    }

    private func dismissReceipt(after delay: Duration) {
        receiptDismissal?.cancel()
        receiptDismissal = Task { @MainActor [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled, let self else { return }
            switch state.phase {
            case .inserted, .undone, .kept: state.phase = .idle
            default: break
            }
        }
    }

    /// The menu's preferences live in the App Group, which only Full Access reaches; without it the
    /// menu leaves them out.
    private func loadMenuPreferences() {
        let defaults = exchange == nil ? nil : KeyboardPreference.shared
        state.sessionLength = defaults.map { DictationSessionLength(in: $0) }
        state.dictatesInKeyboardSetting = defaults.map { KeyboardPreference.dictatesInKeyboard(in: $0) }
        state.sessionStart = if let defaults {
            defaults.bool(forKey: KeyboardPreference.microphoneDenied) ? .allowMicrophone : .start
        } else {
            .allowFullAccess
        }
    }

    private func loadRecent() {
        state.recent = RecentDictation.pruned(exchange?.recent.read() ?? [])
    }

    // MARK: Level

    /// Polls the level the app publishes at the shared UI rate. Reading notify state costs no
    /// file access and keeps at most `KeyboardState.levelHistory` floats.
    private func startLevel() {
        guard levelTimer == nil, let level else { return }
        state.clearLevels()
        let timer = Timer(timeInterval: AudioLevel.uiSampleInterval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.state.appendLevel(level.unitValue) }
        }
        RunLoop.main.add(timer, forMode: .common)
        levelTimer = timer
    }

    private func stopLevel() {
        levelTimer?.invalidate()
        levelTimer = nil
    }
}

/// Lets the keys play the system click, which respects the user's keyboard-click setting.
private final class ClickingInputView: UIInputView, UIInputViewAudioFeedback {
    var enableInputClicksWhenVisible: Bool { true }
}
