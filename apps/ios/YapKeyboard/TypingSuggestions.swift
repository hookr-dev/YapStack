import UIKit
import YapCore

/// Suggestions, autocorrection and next words, all on the phone: the system spell checker, the
/// user's lexicon (text replacements and contact names), a bundled word-frequency list, and next
/// words learned from the user's typing over a bundled table. The lexicon and the list's index
/// are built once per process off the main thread; the list itself is memory-mapped.
@MainActor
final class TypingSuggestions {
    /// Created on the first typed word. Dropped while the keyboard dictates by itself and on a
    /// memory warning, so the spell checker's caches never share the peak with the microphone.
    private var checker: UITextChecker?
    static let language = "en_US"

    /// Shortcut (lowercased) → phrase, from the user's text replacements.
    private static var replacements: [String: String] = [:]
    /// Words the lexicon spells itself, such as contact names, keyed by their lowercase form.
    private static var names: [String: String] = [:]
    private static var loaded = false
    /// Kept for the process, so a word the user kept stays uncorrected until the keyboard is
    /// unloaded.
    static var session = AutocorrectSession()
    /// Suggests from the checker alone, and applies nothing but replacements and contractions,
    /// until the frequency list is indexed.
    private static var autocorrector = Autocorrector(frequencies: nil)
    /// Empty until the bundled table and the learned file are read.
    private static var predictor = NextWordPredictor()
    /// Whether `predictor.learned` has changes the file doesn't have yet.
    private static var learnedChanged = false
    /// Words learned since the last save. Saving every `saveEvery` loses little if the system ends
    /// the keyboard without warning.
    private static var unsaved = 0
    private static let saveEvery = 20
    /// This process's side of Reset learned words.
    private static var reset = LearnedPhrasesReset()
    /// The reset the keyboard's container last unlearned the checker's words for. The checker keeps
    /// them per container, not per process, so this lives in the keyboard's own defaults.
    private static let checkerResetKey = "keyboardCheckerResetApplied"

    /// - Parameter loaded: called on the main actor once the frequency list, the next-word table and
    ///   the learned next words are in memory.
    func load(from controller: UIInputViewController, loaded: @escaping @MainActor () -> Void = {}) {
        guard !Self.loaded else { return }
        Self.loaded = true
        let token = Self.predictor.learned.resetToken
        // UIKit calls back on a background queue: index there, publish on the main actor.
        controller.requestSupplementaryLexicon { @Sendable lexicon in
            let (replacements, names) = Self.index(lexicon.entries.map { ($0.userInput, $0.documentText) })
            Task { @MainActor in
                Self.replacements = replacements
                Self.names = names
            }
        }
        Task.detached(priority: .utility) {
            let frequencies = Bundle.main.url(forResource: "word-frequencies-en", withExtension: "txt")
                .flatMap(WordFrequencies.init(contentsOf:))
            let common = Bundle.main.url(forResource: "next-words-en", withExtension: "txt").flatMap(CommonPhrases.init(contentsOf:))
            let learned = LearnedPhrasesFile.shared?.read(resetToken: token)
            await MainActor.run {
                Self.autocorrector = Autocorrector(frequencies: frequencies)
                Self.predictor.common = common
                // Words learned while the file was being read add to the file's; a reset since makes
                // the merge a no-op.
                if let learned { Self.predictor.learned.merge(learned) }
                loaded()
            }
        }
    }

    nonisolated private static func index(_ entries: [(String, String)]) -> ([String: String], [String: String]) {
        var replacements: [String: String] = [:]
        var names: [String: String] = [:]
        for (input, text) in entries {
            if input.caseInsensitiveCompare(text) == .orderedSame {
                if !text.contains(" ") { names[text.lowercased()] = text }
            } else {
                replacements[input.lowercased()] = text
            }
        }
        return (replacements, names)
    }

    func release() {
        checker = nil
    }

    /// - Parameters:
    ///   - autoApplies: false when the document isn't in English.
    ///   - correctsSpelling: false when Autocorrect is off.
    func slots(in context: DocumentContext, autoApplies: Bool, correctsSpelling: Bool) -> SuggestionSlots {
        let word = SuggestionSlots.currentWord(before: context.before)
        guard !word.isEmpty else { return .empty }
        let checker = spellChecker
        let range = NSRange(location: 0, length: (word as NSString).length)
        let lower = word.lowercased()
        let isKnown = isKnown(word)
        let guesses = isKnown ? [] : checker.guesses(forWordRange: range, in: word, language: Self.language) ?? []
        let nameCompletions = Self.names.lazy
            .filter { $0.key.count > lower.count && $0.key.hasPrefix(lower) }
            .map(\.value).sorted().prefix(2)
        let completions = Array(nameCompletions) + (checker.completions(forPartialWordRange: range, in: word, language: Self.language) ?? [])
        let evidence = WordEvidence(
            typed: word, isKnown: isKnown, guesses: guesses, completions: completions, replacement: Self.replacements[lower]
        )
        return Self.autocorrector.slots(
            for: evidence, before: context.before, rejected: Self.session.rejected, autoApplies: autoApplies,
            correctsSpelling: correctsSpelling,
            original: Self.session.original(at: context)?.typed
        )
    }

    /// Up to three next words at the end of `before`; empty mid-word, and at a sentence start
    /// unless `atSentenceStart`.
    func predictions(before: String, capitalization: AutoCapitalization.Mode, atSentenceStart: Bool) -> [String] {
        Self.predictor.predictions(before: before, capitalization: capitalization, atSentenceStart: atSentenceStart)
    }

    /// Learns a word the user typed with the keys or picked. The caller checks Full Access; the
    /// App Group must be reachable too, or the words couldn't be kept or reset.
    func learn(_ example: PhraseExample) {
        guard LearnedPhrasesFile.shared != nil else { return }
        Self.predictor.learned.learn(example)
        Self.learnedChanged = true
        Self.unsaved += 1
        if Self.unsaved >= Self.saveEvery { saveLearned() }
    }

    /// Writes the learned next words to the App Group, off the main thread, if they changed.
    func saveLearned() {
        guard Self.learnedChanged, let file = LearnedPhrasesFile.shared else { return }
        Self.learnedChanged = false
        Self.unsaved = 0
        let learned = Self.predictor.learned
        Task.detached(priority: .utility) { try? file.write(learned) }
    }

    /// The user tapped their own spelling. Like Apple's keyboard, a word the checker doesn't know is
    /// taught to it, and listed in the App Group so Settings can have the keyboard forget it.
    /// Without Full Access nothing is taught, since it couldn't be reset.
    func keep(_ word: String) {
        guard Self.session.keep(word, isKnown: isKnown(word)), let defaults = KeyboardPreference.shared else { return }
        UITextChecker.learnWord(word)
        let learned = defaults.stringArray(forKey: KeyboardPreference.learnedWords) ?? []
        if !learned.contains(word) { defaults.set(learned + [word], forKey: KeyboardPreference.learnedWords) }
    }

    /// Settings › Keyboard › Reset learned words, applied whenever the keyboard appears: a raise of
    /// the reset token drops this process's next words, and the spell checker unlearns the words
    /// the reset took away, once per container.
    static func applyLearnedWordsReset() {
        guard let defaults = KeyboardPreference.shared else { return }
        let token = defaults.integer(forKey: KeyboardPreference.learnedWordsReset)
        if UserDefaults.standard.integer(forKey: checkerResetKey) < token {
            for word in defaults.stringArray(forKey: KeyboardPreference.wordsToUnlearn) ?? [] {
                UITextChecker.unlearnWord(word)
            }
            UserDefaults.standard.set(token, forKey: checkerResetKey)
        }
        if reset.apply(token: token, to: &predictor.learned) {
            learnedChanged = false
            unsaved = 0
        }
    }

    private var spellChecker: UITextChecker {
        let checker = checker ?? UITextChecker()
        self.checker = checker
        return checker
    }

    /// Spelled right by the checker (which includes words it was taught), a contact name, or a
    /// single letter.
    private func isKnown(_ word: String) -> Bool {
        guard word.count > 1, Self.names[word.lowercased()] == nil else { return true }
        let range = NSRange(location: 0, length: (word as NSString).length)
        return spellChecker.rangeOfMisspelledWord(
            in: word, range: range, startingAt: 0, wrap: false, language: Self.language
        ).location == NSNotFound
    }

    #if DEBUG
    /// For the capture harness: the footprint now, after a second copy of the bundled table, and
    /// with the learned next words filled to their cap. The learned words are put back after.
    static func measureMemory(footprint: () -> Double?) -> [(String, Double?)] {
        var readings: [(String, Double?)] = [("loaded", footprint())]
        let table = Bundle.main.url(forResource: "next-words-en", withExtension: "txt").flatMap(CommonPhrases.init(contentsOf:))
        readings.append(("plus a second table (\(table?.contextCount ?? 0) contexts)", footprint()))
        let kept = predictor.learned
        var full = LearnedPhrases()
        for context in 0..<LearnedPhrases.maxContexts {
            for follower in 0..<LearnedPhrases.maxFollowers {
                full.learn(PhraseExample(word: "word\(follower)x\(context % 97)", context: .words(["context\(context)", "next\(context)"])))
            }
        }
        predictor.learned = full
        readings.append(("learned at cap (\(full.contextCount) contexts)", footprint()))
        predictor.learned = kept
        withExtendedLifetime(table) {}
        return readings
    }
    #endif
}
