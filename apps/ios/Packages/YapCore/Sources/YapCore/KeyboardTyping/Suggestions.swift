import Foundation

/// The three suggestion slots, arranged as Apple's bar does: the word as typed on the left, the
/// best candidate in the middle, another on the right. When space would replace the typed word, the
/// middle slot holds that correction and is marked. Straight after a correction, the left slot
/// offers the word as it was typed instead.
public struct SuggestionSlots: Equatable, Sendable {
    public struct Slot: Equatable, Sendable {
        public enum Kind: Equatable, Sendable {
            /// The word exactly as typed: keeps it.
            case typed
            /// What was typed before a correction replaced it: puts it back.
            case original
            case candidate
            /// A likely next word, offered when no word is being typed.
            case prediction
            /// An emoji the typed word names, with its name for VoiceOver: replaces the word.
            case emoji(name: String)
        }

        public let text: String
        public let kind: Kind

        public init(text: String, kind: Kind = .candidate) {
            self.text = text
            self.kind = kind
        }

        /// Shown in quotes: the user's own spelling rather than a suggestion.
        public var isTyped: Bool { kind == .typed || kind == .original }
    }

    public let typed: String
    public let slots: [Slot]
    /// What space or punctuation puts in place of the typed word, in the typed word's case.
    public let autocorrection: String?

    public static let empty = SuggestionSlots(typed: "", slots: [], autocorrection: nil)

    public var isEmpty: Bool { slots.isEmpty }

    /// Next words in the three slots, best first, when no word is being typed.
    public static func predicted(_ words: [String]) -> SuggestionSlots {
        SuggestionSlots(typed: "", slots: words.prefix(3).map { Slot(text: $0, kind: .prediction) }, autocorrection: nil)
    }
    public var middleIsCorrection: Bool { autocorrection != nil }

    /// The slots with an emoji the typed word names in the last place: after the word as typed and
    /// the marked correction or best candidate, in place of the other candidate, which ranks below
    /// both. Never the middle when a correction holds it. `glyph` is the emoji in the user's tone.
    public func offering(emoji: Emoji?, as glyph: String? = nil) -> SuggestionSlots {
        guard let emoji, !typed.isEmpty, !slots.isEmpty else { return self }
        let slot = Slot(text: glyph ?? emoji.glyph, kind: .emoji(name: emoji.name))
        return SuggestionSlots(typed: typed, slots: slots.prefix(2) + [slot], autocorrection: autocorrection)
    }

    /// - Parameters:
    ///   - typed: the partial word before the cursor.
    ///   - corrections: spelling corrections, best first.
    ///   - completions: words that start with `typed`, best first.
    ///   - autocorrection: what space applies, if anything; it takes the middle slot.
    ///   - original: what the user typed before `typed` was a correction; it takes the left slot.
    public static func arrange(
        typed: String, corrections: [String], completions: [String], autocorrection: String? = nil, original: String? = nil
    ) -> SuggestionSlots {
        guard !typed.isEmpty else { return .empty }
        let correction = autocorrection.map { matchCase($0, to: typed) }.flatMap { $0 == typed ? nil : $0 }
        var seen: Set<String> = [typed.lowercased()]
        if let original { seen.insert(original.lowercased()) }
        let others = ([correction].compactMap { $0 } + (corrections + completions).map { matchCase($0, to: typed) })
            .filter { seen.insert($0.lowercased()).inserted }
        let middle = others.first
        let right = others.dropFirst().first
        let left = original.map { Slot(text: $0, kind: .original) } ?? Slot(text: typed, kind: .typed)
        let slots = [left] + [middle, right].compactMap { $0.map { Slot(text: $0) } }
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
        String(before.reversed().prefix(while: isWordCharacter).reversed())
    }

    static func isWordCharacter(_ character: Character) -> Bool {
        character.isLetter || character.isNumber || character == "'" || character == "’"
    }
}

/// Fields where suggestions would leak or mislead: passwords, one-time codes, URLs and email
/// addresses, digit pads, and fields that turn autocorrection off. Fields that turn spell checking
/// or predictions off are never learned from, and the latter show no next words.
public struct SuggestionPolicy: Equatable, Sendable {
    public var isSecure: Bool
    public var isURLOrEmail: Bool
    public var isOneTimeCode: Bool
    public var autocorrectionDisabled: Bool
    public var isDigitPad: Bool
    public var spellCheckingDisabled: Bool
    public var predictionDisabled: Bool

    public init(
        isSecure: Bool = false, isURLOrEmail: Bool = false, isOneTimeCode: Bool = false, autocorrectionDisabled: Bool = false,
        isDigitPad: Bool = false, spellCheckingDisabled: Bool = false, predictionDisabled: Bool = false
    ) {
        self.isSecure = isSecure
        self.isURLOrEmail = isURLOrEmail
        self.isOneTimeCode = isOneTimeCode
        self.autocorrectionDisabled = autocorrectionDisabled
        self.isDigitPad = isDigitPad
        self.spellCheckingDisabled = spellCheckingDisabled
        self.predictionDisabled = predictionDisabled
    }

    public var allowsSuggestions: Bool {
        !(isSecure || isURLOrEmail || isOneTimeCode || autocorrectionDisabled || isDigitPad)
    }

    /// Next words after a space or a sentence's end.
    public var allowsPredictions: Bool {
        allowsSuggestions && !predictionDisabled
    }

    /// Whether what is typed here may teach the keyboard next words.
    public var allowsLearning: Bool {
        allowsPredictions && !spellCheckingDisabled && !isPrivateField
    }

    /// Passwords, codes, user names, email addresses and URLs: dictated text there never goes to
    /// an AI provider or into history.
    public var isPrivateField: Bool {
        isSecure || isURLOrEmail || isOneTimeCode
    }

    /// The policy for a host field's traits.
    public init(_ field: FieldTraits) {
        let content = field.contentType
        self.init(
            isSecure: field.isSecureTextEntry || content == .password || content == .newPassword,
            isURLOrEmail: field.keyboard == .url || field.keyboard == .email
                || content == .url || content == .email || content == .username,
            isOneTimeCode: content == .oneTimeCode,
            autocorrectionDisabled: field.autocorrectionDisabled,
            isDigitPad: field.keyboard.isDigitPad,
            spellCheckingDisabled: field.spellCheckingDisabled,
            predictionDisabled: field.predictionDisabled
        )
    }
}

/// The host field's traits the keyboard reads from its text document proxy.
public struct FieldTraits: Equatable, Sendable {
    /// `UITextContentType` raw values; YapStackTests checks them against UIKit.
    public struct ContentType: RawRepresentable, Equatable, Sendable {
        public let rawValue: String
        public init(rawValue: String) { self.rawValue = rawValue }

        public static let password = ContentType(rawValue: "password")
        public static let newPassword = ContentType(rawValue: "new-password")
        public static let oneTimeCode = ContentType(rawValue: "one-time-code")
        public static let username = ContentType(rawValue: "username")
        public static let email = ContentType(rawValue: "email")
        public static let url = ContentType(rawValue: "url")
    }

    public enum Keyboard: Sendable {
        case url, webSearch, email, other
        /// Digits only: `.numberPad` and `.asciiCapableNumberPad`.
        case numberPad
        /// Digits and the decimal separator.
        case decimalPad

        public var isDigitPad: Bool { self == .numberPad || self == .decimalPad }
    }

    public var contentType: ContentType?
    public var keyboard: Keyboard
    public var isSecureTextEntry: Bool
    public var autocorrectionDisabled: Bool
    public var spellCheckingDisabled: Bool
    /// The field set `inlinePredictionType` to `.no`.
    public var predictionDisabled: Bool
    /// The field asked for `.asciiCapable`: Apple's keyboard offers no emoji there.
    public var isASCIICapable: Bool

    public init(
        contentType: ContentType? = nil, keyboard: Keyboard = .other, isSecureTextEntry: Bool = false,
        autocorrectionDisabled: Bool = false, spellCheckingDisabled: Bool = false, predictionDisabled: Bool = false,
        isASCIICapable: Bool = false
    ) {
        self.contentType = contentType
        self.keyboard = keyboard
        self.isSecureTextEntry = isSecureTextEntry
        self.autocorrectionDisabled = autocorrectionDisabled
        self.spellCheckingDisabled = spellCheckingDisabled
        self.predictionDisabled = predictionDisabled
        self.isASCIICapable = isASCIICapable
    }
}

/// Long-press alternates for a key, Apple's order: the key itself first.
///
/// Adapted from KeyboardKit 9.9.2 (`Callouts+Actions.swift`, MIT, Copyright (c) 2016-2025 Daniel
/// Saidi). See apps/ios/THIRD_PARTY_NOTICES.md.
public enum KeyAlternates: Sendable {
    public static func alternates(for key: String, in keyboard: FieldTraits.Keyboard = .other) -> [String]? {
        let lower = key.lowercased()
        if let letters = englishLetters[lower] {
            let characters = letters.map(String.init)
            return key == lower ? characters : characters.map { $0.uppercased() }
        }
        if key == ".com" { return domains }
        if key == ".", keyboard == .email || keyboard == .webSearch { return ["."] + domains }
        return symbols[key].map { $0.map(String.init) }
    }

    /// The endings Apple's iOS 27 keyboard offers on the URL row's `.com` key, and on `.` in email
    /// and web search fields. A URL field's `.` offers only the ellipsis, as Apple's does.
    static let domains = [".com", ".net", ".org", ".edu", ".us"]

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
