import Foundation

/// The three suggestion slots, arranged as Apple's bar does: the word as typed on the left, the
/// best candidate in the middle, another on the right. When space would replace the typed word, the
/// middle slot holds that correction and is marked.
public struct SuggestionSlots: Equatable, Sendable {
    public struct Slot: Equatable, Sendable {
        public let text: String
        /// The word exactly as typed, shown in quotes.
        public let isTyped: Bool

        public init(text: String, isTyped: Bool = false) {
            self.text = text
            self.isTyped = isTyped
        }
    }

    public let typed: String
    public let slots: [Slot]
    /// What space or punctuation puts in place of the typed word, in the typed word's case.
    public let autocorrection: String?

    public static let empty = SuggestionSlots(typed: "", slots: [], autocorrection: nil)

    public var isEmpty: Bool { slots.isEmpty }
    public var middleIsCorrection: Bool { autocorrection != nil }

    /// - Parameters:
    ///   - typed: the partial word before the cursor.
    ///   - corrections: spelling corrections, best first.
    ///   - completions: words that start with `typed`, best first.
    ///   - autocorrection: what space applies, if anything; it takes the middle slot.
    public static func arrange(
        typed: String, corrections: [String], completions: [String], autocorrection: String? = nil
    ) -> SuggestionSlots {
        guard !typed.isEmpty else { return .empty }
        let correction = autocorrection.map { matchCase($0, to: typed) }.flatMap { $0 == typed ? nil : $0 }
        var seen: Set<String> = [typed.lowercased()]
        let others = ([correction].compactMap { $0 } + (corrections + completions).map { matchCase($0, to: typed) })
            .filter { seen.insert($0.lowercased()).inserted }
        let middle = others.first
        let right = others.dropFirst().first
        let slots = [Slot(text: typed, isTyped: true)] + [middle, right].compactMap { $0.map { Slot(text: $0) } }
        return SuggestionSlots(typed: typed, slots: slots, autocorrection: correction)
    }

    /// "Teh" → "The", "TEH" → "THE"; a lower-case typed word leaves proper nouns alone.
    static func matchCase(_ word: String, to typed: String) -> String {
        if typed.count > 1, typed == typed.uppercased(), typed != typed.lowercased() { return word.uppercased() }
        if let first = typed.first, first.isUppercase, let wordFirst = word.first {
            return wordFirst.uppercased() + word.dropFirst()
        }
        return word
    }

    /// The word the cursor is at the end of: letters, digits and apostrophes back to the last
    /// separator. Empty after a space or punctuation.
    public static func currentWord(before: String) -> String {
        let word = before.reversed().prefix(while: { $0.isLetter || $0.isNumber || $0 == "'" || $0 == "’" })
        return String(word.reversed())
    }

    /// What picking `slot` does: delete the typed word and insert the slot's text and a space.
    public static func application(of slot: Slot, typed: String) -> (deleteCount: Int, insert: String) {
        (typed.count, slot.text + " ")
    }
}

/// Fields where suggestions would leak or mislead: passwords, one-time codes, URLs and email
/// addresses, and fields that turn autocorrection off.
public struct SuggestionPolicy: Equatable, Sendable {
    public var isSecure: Bool
    public var isURLOrEmail: Bool
    public var isOneTimeCode: Bool
    public var autocorrectionDisabled: Bool

    public init(isSecure: Bool = false, isURLOrEmail: Bool = false, isOneTimeCode: Bool = false, autocorrectionDisabled: Bool = false) {
        self.isSecure = isSecure
        self.isURLOrEmail = isURLOrEmail
        self.isOneTimeCode = isOneTimeCode
        self.autocorrectionDisabled = autocorrectionDisabled
    }

    public var allowsSuggestions: Bool {
        !(isSecure || isURLOrEmail || isOneTimeCode || autocorrectionDisabled)
    }
}

/// Long-press alternates for a key, Apple's order: the key itself first.
///
/// Adapted from KeyboardKit 9.9.2 (`Callouts+Actions.swift`, MIT, Copyright (c) 2016-2025 Daniel
/// Saidi). See apps/ios/THIRD_PARTY_NOTICES.md.
public enum KeyAlternates: Sendable {
    public static func alternates(for key: String) -> [String]? {
        let lower = key.lowercased()
        if let letters = englishLetters[lower] {
            let characters = letters.map(String.init)
            return key == lower ? characters : characters.map { $0.uppercased() }
        }
        return symbols[key].map { $0.map(String.init) }
    }

    static let englishLetters: [String: String] = [
        "a": "aàáâäǎæãåāăą",
        "c": "cçćčċ",
        "d": "dďð",
        "e": "eèéêëēėę",
        "g": "gğġ",
        "h": "hħ",
        "i": "iîìíïǐĩī",
        "k": "kķ",
        "l": "lłļľ",
        "n": "nñńņň",
        "o": "oòóôöǒœøõōő",
        "r": "rř",
        "s": "sßśšŝṣș",
        "t": "tțťþ",
        "u": "uǔûùúüũū",
        "w": "wŵ",
        "y": "yýŷÿ",
        "z": "zźžż",
    ]

    static let symbols: [String: String] = [
        "0": "0°",
        "$": "$€£¥₩₽¢",
        "€": "€$£₽¥¢₩",
        "£": "£€$₽¥¢₩",
        "¥": "¥$₽€¢£₩",
        "-": "-–—•",
        "/": "/\\",
        "&": "&§",
        "\"": "\"„“”«»",
        ".": ".…",
        "?": "?¿",
        "!": "!¡",
        "'": "'’‘`",
        "%": "%‰",
        "=": "=≠≈",
    ]
}
