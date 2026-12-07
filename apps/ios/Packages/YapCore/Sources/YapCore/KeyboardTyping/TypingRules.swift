import Foundation

/// Shift as Apple's keyboard does it: a tap shifts the next letter, a quick second tap locks caps,
/// and a tap on a locked or shifted key turns it off.
public struct ShiftLatch: Equatable, Sendable {
    public enum State: Equatable, Sendable {
        case off, once, locked
    }

    /// The longest gap between two taps that still counts as a double tap.
    public static let doubleTapWindow: TimeInterval = 0.35

    public private(set) var state: State
    private var lastTap: Date?

    public init(_ state: State = .off) {
        self.state = state
    }

    public mutating func tap(at now: Date) {
        let isDoubleTap = lastTap.map { now.timeIntervalSince($0) < Self.doubleTapWindow } ?? false
        if isDoubleTap {
            state = .locked
            lastTap = nil
            return
        }
        state = state == .off ? .once : .off
        lastTap = now
    }

    /// A letter was typed: a one-shot shift is used up, caps lock stays.
    public mutating func typedCharacter() {
        if state == .once { state = .off }
        lastTap = nil
    }

    /// The document asks for a capital (or stops asking). Caps lock wins over both.
    public mutating func autoCapitalize(_ shouldCapitalize: Bool) {
        guard state != .locked else { return }
        state = shouldCapitalize ? .once : .off
    }
}

/// When the next letter should be a capital, from the field's autocapitalization type and the text
/// before the cursor.
public enum AutoCapitalization: Sendable {
    public enum Mode: Sendable {
        case none, words, sentences, allCharacters
    }

    public static func shouldCapitalize(mode: Mode, before: String) -> Bool {
        switch mode {
        case .none: return false
        case .allCharacters: return true
        case .words:
            guard let last = before.last else { return true }
            return last.isWhitespace
        case .sentences:
            return startsSentence(before)
        }
    }

    /// At the start of the field or a line, or after ". ", "! ", "? " (closing quotes and brackets
    /// may sit between the punctuation and the space).
    static func startsSentence(_ before: String) -> Bool {
        guard let last = before.last else { return true }
        guard last.isWhitespace else { return false }
        let body = before.reversed().drop(while: { $0.isWhitespace && $0 != "\n" })
        guard let first = body.first else { return true }
        if first == "\n" { return true }
        let mark = body.drop(while: { closers.contains($0) }).first
        return mark.map { ".!?".contains($0) } ?? false
    }

    static let closers: Set<Character> = ["\"", "'", ")", "]", "”", "’"]
}

/// Rules that follow a key press: a double space types a period, and the number layers return to
/// letters after a space.
public enum TypingRules: Sendable {
    /// A second space within this long after the first turns "word␣" into "word.␣".
    public static let doubleSpaceWindow: TimeInterval = 0.6

    /// Whether this space should replace the one before it with ". ". The space before must follow
    /// a letter, digit or closing quote or bracket, as on Apple's keyboard.
    public static func doubleSpaceMakesPeriod(before: String, sinceLastSpace: TimeInterval?) -> Bool {
        guard let sinceLastSpace, sinceLastSpace < doubleSpaceWindow, before.hasSuffix(" ") else { return false }
        let beforeSpace = before.dropLast()
        guard let last = beforeSpace.last else { return false }
        return last.isLetter || last.isNumber || AutoCapitalization.closers.contains(last)
    }

    public enum Layer: Equatable, Sendable {
        case letters, numbers, symbols
    }

    /// The layer after typing `text` on `layer`. Space (and an apostrophe, as Apple does) returns
    /// the number and symbol layers to letters.
    public static func layer(after text: String, on layer: Layer) -> Layer {
        guard layer != .letters else { return .letters }
        return text == " " || text == "'" ? .letters : layer
    }

    /// How many characters a word delete removes: trailing whitespace, then the word (or the run of
    /// punctuation) before it.
    public static func wordDeletionLength(before: String) -> Int {
        guard !before.isEmpty else { return 0 }
        var count = 0
        var index = before.endIndex
        func previous() -> Character? {
            index > before.startIndex ? before[before.index(before: index)] : nil
        }
        while let character = previous(), character.isWhitespace, character != "\n" {
            index = before.index(before: index)
            count += 1
        }
        if count == 0, previous() == "\n" { return 1 }
        guard let first = previous() else { return count }
        let isWord = { (character: Character) in character.isLetter || character.isNumber || character == "'" || character == "’" }
        let matchesWord = isWord(first)
        while let character = previous(), !character.isWhitespace, isWord(character) == matchesWord {
            index = before.index(before: index)
            count += 1
        }
        return max(count, 1)
    }
}

/// Holding delete: one character at once, then after a pause characters at a steady rate, then
/// whole words, as Apple's keyboard accelerates.
public enum DeleteRepeat: Sendable {
    public enum Unit: Equatable, Sendable {
        case character, word
    }

    public struct Step: Equatable, Sendable {
        /// Seconds to wait before this step.
        public let delay: TimeInterval
        public let unit: Unit
    }

    public static let initialDelay: TimeInterval = 0.5
    public static let characterInterval: TimeInterval = 0.1
    /// Characters deleted by repeat before it switches to words.
    public static let characterRepeats = 20
    public static let wordInterval: TimeInterval = 0.2

    /// Step 0 is the press itself; step 1 waits `initialDelay`.
    public static func step(_ index: Int) -> Step {
        switch index {
        case 0: Step(delay: 0, unit: .character)
        case 1: Step(delay: initialDelay, unit: .character)
        case 2...characterRepeats: Step(delay: characterInterval, unit: .character)
        default: Step(delay: wordInterval, unit: .word)
        }
    }
}
