import Foundation

/// The three suggestion slots, arranged as Apple's bar does: the word as typed on the left, the
/// best candidate in the middle, another on the right. Nothing is replaced automatically; the
/// middle slot is marked when it is a correction, which is what space would apply on Apple's
/// keyboard.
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
    /// The middle slot corrects the typed word (a spelling guess or a text replacement).
    public let middleIsCorrection: Bool

    public static let empty = SuggestionSlots(typed: "", slots: [], middleIsCorrection: false)

    public var isEmpty: Bool { slots.isEmpty }

    /// - Parameters:
    ///   - typed: the partial word before the cursor.
    ///   - isMisspelled: the spell checker doesn't know `typed`.
    ///   - guesses: spelling corrections, best first.
    ///   - completions: words that start with `typed`, best first.
    ///   - replacement: the user's text replacement or contact matching `typed`.
    public static func arrange(
        typed: String, isMisspelled: Bool, guesses: [String], completions: [String], replacement: String? = nil
    ) -> SuggestionSlots {
        guard !typed.isEmpty else { return .empty }
        let correction: String? = replacement ?? (isMisspelled ? guesses.first : nil)
        var candidates: [String] = []
        if let correction { candidates.append(correction) }
        candidates += isMisspelled ? Array(guesses.dropFirst(correction == guesses.first ? 1 : 0)) : []
        candidates += completions
        var seen: Set<String> = [typed.lowercased()]
        let others = candidates
            .map { matchCase($0, to: typed) }
            .filter { seen.insert($0.lowercased()).inserted }
        let middle = others.first
        let right = others.dropFirst().first
        let slots = [Slot(text: typed, isTyped: true)] + [middle, right].compactMap { $0.map { Slot(text: $0) } }
        let corrects = correction.map { $0.lowercased() == middle?.lowercased() } ?? false
        return SuggestionSlots(typed: typed, slots: slots, middleIsCorrection: corrects)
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
