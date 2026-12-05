import UIKit
import YapCore

/// Suggestions and autocorrection from the system spell checker, the user's lexicon (text
/// replacements and contact names) and a bundled word-frequency list. Everything stays on the
/// phone. The checker's dictionary lives in the system frameworks; the lexicon is asked for once
/// per process and indexed off the main thread; the frequency list is memory-mapped.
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
    private static var lexiconRequested = false
    /// Kept for the process, so a word the user turned down stays uncorrected until the keyboard
    /// is unloaded.
    static var session = AutocorrectSession()
    private static let autocorrector = Autocorrector(frequencies: Bundle.main
        .url(forResource: "word-frequencies-en", withExtension: "txt")
        .flatMap(WordFrequencies.init(contentsOf:)))

    func loadLexicon(from controller: UIInputViewController) {
        guard !Self.lexiconRequested else { return }
        Self.lexiconRequested = true
        // UIKit calls back on a background queue: index there, publish on the main actor.
        controller.requestSupplementaryLexicon { @Sendable lexicon in
            let (replacements, names) = Self.index(lexicon.entries.map { ($0.userInput, $0.documentText) })
            Task { @MainActor in
                Self.replacements = replacements
                Self.names = names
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

    func slots(before: String) -> SuggestionSlots {
        let word = SuggestionSlots.currentWord(before: before)
        guard !word.isEmpty else { return .empty }
        let checker = checker ?? UITextChecker()
        self.checker = checker
        let range = NSRange(location: 0, length: (word as NSString).length)
        let lower = word.lowercased()
        let isName = Self.names[lower] != nil
        let isKnown = isName || word.count == 1 || checker.rangeOfMisspelledWord(
            in: word, range: range, startingAt: 0, wrap: false, language: Self.language
        ).location == NSNotFound
        let guesses = isKnown ? [] : checker.guesses(forWordRange: range, in: word, language: Self.language) ?? []
        let nameCompletions = Self.names.lazy
            .filter { $0.key.count > lower.count && $0.key.hasPrefix(lower) }
            .map(\.value).sorted().prefix(2)
        let completions = Array(nameCompletions) + (checker.completions(forPartialWordRange: range, in: word, language: Self.language) ?? [])
        let evidence = WordEvidence(
            typed: word, isKnown: isKnown, guesses: guesses, completions: completions, replacement: Self.replacements[lower]
        )
        return Self.autocorrector.slots(for: evidence, before: before, rejected: Self.session.rejected)
    }

    /// The user tapped the word as typed: Apple's keyboard learns it, and so does the checker here.
    func keep(_ word: String) {
        Self.session.keep(word)
        if !UITextChecker.hasLearnedWord(word) { UITextChecker.learnWord(word) }
    }
}
