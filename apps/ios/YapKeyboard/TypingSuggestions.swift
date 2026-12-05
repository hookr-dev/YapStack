import UIKit
import YapCore

/// Suggestions and autocorrection from the system spell checker, the user's lexicon (text
/// replacements and contact names) and a bundled word-frequency list. Everything stays on the
/// phone. The checker's dictionary lives in the system frameworks; the lexicon and the frequency
/// list's index are built once per process off the main thread, and the list itself is
/// memory-mapped.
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

    func load(from controller: UIInputViewController) {
        guard !Self.loaded else { return }
        Self.loaded = true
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
            await MainActor.run { Self.autocorrector = Autocorrector(frequencies: frequencies) }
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

    /// - Parameter autoApplies: false when the document isn't in English.
    func slots(in context: DocumentContext, autoApplies: Bool) -> SuggestionSlots {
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
            original: Self.session.original(at: context)?.typed
        )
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

    /// Settings › Keyboard › Reset Keyboard Dictionary, carried out when the keyboard next opens.
    static func forgetLearnedWordsIfAsked() {
        guard let defaults = KeyboardPreference.shared, defaults.bool(forKey: KeyboardPreference.forgetLearnedWords) else { return }
        for word in defaults.stringArray(forKey: KeyboardPreference.learnedWords) ?? [] {
            UITextChecker.unlearnWord(word)
        }
        defaults.removeObject(forKey: KeyboardPreference.learnedWords)
        defaults.set(false, forKey: KeyboardPreference.forgetLearnedWords)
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
}
