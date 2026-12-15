import Foundation

/// What a next word follows: the start of a sentence, or the last one or two words of the
/// sentence, lower case, oldest first.
public enum PhraseContext: Equatable, Sendable {
    case sentenceStart
    case words([String])

    /// The context at the cursor, or nil where no next word fits: in the middle of a word, straight
    /// after a comma or a symbol, or after a token that isn't a word, such as an address.
    public init?(before: String) {
        guard let last = before.last else {
            self = .sentenceStart
            return
        }
        guard last.isWhitespace || Self.sentenceEnds.contains(last) else { return nil }
        let trimmed = before.reversed().drop(while: { $0.isWhitespace && $0 != "\n" })
        guard let end = trimmed.first, end != "\n" else {
            self = .sentenceStart
            return
        }
        if Self.endsSentence(String(trimmed.reversed())) {
            self = .sentenceStart
            return
        }
        // The sentence's last words: tokens back to one that ends a sentence, on the last line.
        let line = String(trimmed.prefix(while: { $0 != "\n" }).reversed())
        var words: [String] = []
        for token in line.split(whereSeparator: \.isWhitespace).reversed() {
            guard words.count < 2, !Self.endsSentence(token), let word = Self.word(in: token) else { break }
            words.insert(word.lowercased(), at: 0)
        }
        guard !words.isEmpty else { return nil }
        self = .words(words)
    }

    /// The word a token holds once opening quotes and brackets, and trailing punctuation and closing
    /// ones, are dropped, if it is made only of letters and apostrophes. A curly apostrophe is stored
    /// straight, so "don’t" and "don't" are one word.
    static func word(in token: Substring) -> String? {
        let core = token
            .drop(while: { Self.openers.contains($0) })
            .reversed().drop(while: {
                Self.pauses.contains($0) || Self.sentenceEnds.contains($0) || AutoCapitalization.closers.contains($0)
            }).reversed()
            .map { $0 == "’" ? "'" : $0 }
        guard !core.isEmpty, core.count <= LearnedPhrases.maxWordLength,
              core.allSatisfy({ $0.isLetter || $0 == "'" || $0 == "’" })
        else { return nil }
        return String(core)
    }

    static let sentenceEnds: Set<Character> = [".", "!", "?"]

    /// Whether `text` ends with ".", "!" or "?", closing quotes and brackets aside.
    static func endsSentence<Text: StringProtocol>(_ text: Text) -> Bool {
        text.reversed().drop(while: { AutoCapitalization.closers.contains($0) }).first.map(sentenceEnds.contains) ?? false
    }
    static let pauses: Set<Character> = [",", ";", ":"]
    static let openers: Set<Character> = ["\"", "'", "(", "[", "“", "‘"]

    /// The lookup keys, longest first: the two words, then the last one.
    var keys: [String] {
        switch self {
        case .sentenceStart: [LearnedPhrases.sentenceStartKey]
        case let .words(words): words.count == 2 ? [words.joined(separator: " "), words[1]] : [words[0]]
        }
    }

    /// The context after `word`, which ended a sentence when `endsSentence`.
    func following(_ word: String, endsSentence: Bool) -> PhraseContext {
        if endsSentence { return .sentenceStart }
        let previous: [String] = if case let .words(words) = self { words } else { [] }
        return .words(Array((previous + [word.lowercased()]).suffix(2)))
    }
}

/// One word the user typed with the keyboard's keys, and the words they typed before it.
public struct PhraseExample: Equatable, Sendable {
    public let word: String
    public let context: PhraseContext

    public init(word: String, context: PhraseContext) {
        self.word = word
        self.context = context
    }
}

/// The words the user typed in one unbroken run of the keyboard's own keys. It is the only thing the
/// keyboard learns from: a word that began in the document's own text, or any text after the cursor
/// moved, a dictation went in or the field changed, is never learned.
public struct TypedRun: Equatable, Sendable {
    enum Lead: Equatable, Sendable {
        /// No run under way.
        case idle
        /// A run that started mid-sentence: the words before it are the document's, so the next
        /// word is learned with no context.
        case unknown
        case known(PhraseContext)
    }

    private(set) var lead = Lead.idle
    /// Keys typed since the last space.
    private var pending = 0
    /// False when the token being typed began in the document's own text.
    private var pendingIsOurs = true
    /// The field the run is in. A run never spans two fields, and nothing typed in a field that
    /// refuses learning (`SuggestionPolicy.allowsLearning`) is kept, even as context.
    private var field: FieldTraits?

    public init() {}

    private var learnsHere: Bool { field.map { SuggestionPolicy($0).allowsLearning } ?? false }

    /// The host field, read again whenever the document changes. Another field, or the same field
    /// with other traits, ends the run.
    public mutating func observe(_ field: FieldTraits) {
        guard field != self.field else { return }
        breakRun()
        self.field = field
    }

    /// A character key typed `text` at the end of `before`.
    public mutating func typed(_ text: String, before: String) {
        guard learnsHere else { return breakRun() }
        if lead == .idle {
            lead = AutoCapitalization.startsSentence(before) ? .known(.sentenceStart) : .unknown
            pending = 0
            pendingIsOurs = before.last.map(\.isWhitespace) ?? true
        }
        pending += text.count
    }

    public mutating func deletedBackward() {
        if pending > 0 {
            pending -= 1
        } else {
            breakRun()
        }
    }

    /// A space or return closed `token`, the document's text since the previous space after any
    /// autocorrection. Returns what to learn, if anything.
    public mutating func ended(_ token: String) -> PhraseExample? {
        guard learnsHere else {
            breakRun()
            return nil
        }
        let previous = lead
        guard previous != .idle else { return nil }
        defer {
            pending = 0
            pendingIsOurs = true
        }
        guard pendingIsOurs, pending > 0, let word = PhraseContext.word(in: Substring(token)) else {
            lead = .unknown
            return nil
        }
        let endsSentence = PhraseContext.endsSentence(token)
        switch previous {
        case let .known(context):
            lead = .known(context.following(word, endsSentence: endsSentence))
            return PhraseExample(word: word, context: context)
        default:
            lead = .known(PhraseContext.words([]).following(word, endsSentence: endsSentence))
            return nil
        }
    }

    /// Return, or a double space's period: the next word starts a sentence.
    public mutating func endedSentence() {
        guard lead != .idle else { return }
        lead = .known(.sentenceStart)
    }

    /// Anything other than the keyboard's keys moved the text or the cursor.
    public mutating func breakRun() {
        lead = .idle
        pending = 0
        pendingIsOurs = true
    }
}

/// Next words learned from the user's own typing: how often each word followed a context. Capped,
/// kept on the phone in the App Group, never sent anywhere.
public struct LearnedPhrases: Codable, Equatable, Sendable {
    struct Use: Codable, Equatable, Sendable {
        var count: Int
        var lastUsed: Int
    }

    /// Context key ("^", "word" or "word word") → next word → how often and how lately.
    private(set) var followers: [String: [String: Use]] = [:]
    private var clock = 0
    /// The Reset learned words this was learned after (`KeyboardPreference.learnedWordsReset`). A
    /// model from before the latest reset is dropped wherever it turns up.
    public private(set) var resetToken = 0

    public static let sentenceStartKey = "^"
    public static let maxContexts = 2_000
    public static let maxFollowers = 6
    public static let maxWordLength = 24

    public init(resetToken: Int = 0) {
        self.resetToken = resetToken
    }

    public var isEmpty: Bool { followers.isEmpty }
    public var contextCount: Int { followers.count }

    public mutating func learn(_ example: PhraseExample) {
        let word = Self.stored(example.word, startsSentence: example.context == .sentenceStart)
        clock += 1
        for key in example.context.keys {
            var next = followers[key] ?? [:]
            next[word, default: Use(count: 0, lastUsed: 0)].count += 1
            next[word]?.lastUsed = clock
            if next.count > Self.maxFollowers, let weakest = next.min(by: { Self.rank($0.value, $0.key) < Self.rank($1.value, $1.key) }) {
                next[weakest.key] = nil
            }
            followers[key] = next
        }
        if followers.count > Self.maxContexts { evictOldContexts() }
    }

    /// Adds `other`'s counts to these, as when the file is read after some words were learned in
    /// memory. A model from another reset is ignored.
    public mutating func merge(_ other: LearnedPhrases) {
        guard other.resetToken == resetToken else { return }
        for (key, next) in other.followers {
            var mine = followers[key] ?? [:]
            for (word, use) in next {
                let current = mine[word]
                mine[word] = Use(count: (current?.count ?? 0) + use.count, lastUsed: max(current?.lastUsed ?? 0, use.lastUsed))
            }
            while mine.count > Self.maxFollowers, let weakest = mine.min(by: { Self.rank($0.value, $0.key) < Self.rank($1.value, $1.key) }) {
                mine[weakest.key] = nil
            }
            followers[key] = mine
        }
        clock = max(clock, other.clock)
        if followers.count > Self.maxContexts { evictOldContexts() }
    }

    /// The next words seen after `key`, most used first, then most recent.
    func next(after key: String) -> [(word: String, count: Int)] {
        (followers[key] ?? [:])
            .sorted { (Self.rank($0.value, $0.key)) > (Self.rank($1.value, $1.key)) }
            .map { ($0.key, $0.value.count) }
    }

    private static func rank(_ use: Use, _ word: String) -> (Int, Int, String) {
        (use.count, use.lastUsed, word)
    }

    /// Drops the least recently used contexts down to 90% of the cap, so eviction runs rarely.
    private mutating func evictOldContexts() {
        let keep = Self.maxContexts * 9 / 10
        let recent = followers.map { key, next in (key: key, lastUsed: next.values.map(\.lastUsed).max() ?? 0) }
            .sorted { ($0.lastUsed, $0.key) > ($1.lastUsed, $1.key) }
            .prefix(keep)
        let kept = Set(recent.map(\.key))
        followers = followers.filter { kept.contains($0.key) }
    }

    /// A word that starts a sentence is stored in lower case, so it can follow other words too;
    /// "I" and a name keep their capitals.
    static func stored(_ word: String, startsSentence: Bool) -> String {
        let lower = word.lowercased()
        if lower == "i" || lower.hasPrefix("i'") || lower.hasPrefix("i’") { return "I" + word.dropFirst() }
        guard startsSentence, let first = word.first, first.isUppercase, word.dropFirst() == lower.dropFirst() else { return word }
        return lower
    }
}

/// The bundled table of common next words, used until the user's own typing says otherwise.
public struct CommonPhrases: Equatable, Sendable {
    private let next: [String: [String]]

    /// Tab-separated lines: a context, then its next words, most likely first. "^" is the sentence
    /// start and "#" starts a comment.
    public init(text: String) {
        var next: [String: [String]] = [:]
        for line in text.split(separator: "\n") where !line.hasPrefix("#") {
            let fields = line.split(separator: "\t")
            guard fields.count > 1 else { continue }
            next[fields[0].lowercased()] = fields.dropFirst().map(String.init)
        }
        self.next = next
    }

    public init?(contentsOf url: URL) {
        guard let text = try? String(contentsOf: url, encoding: .utf8) else { return nil }
        self.init(text: text)
    }

    public var contextCount: Int { next.count }

    func next(after key: String) -> [String] { next[key] ?? [] }
}

/// Up to three likely next words when no word is being typed, as Apple's keyboard offers them.
public struct NextWordPredictor: Sendable {
    public var learned: LearnedPhrases
    public var common: CommonPhrases?

    public static let count = 3
    /// A word learned once follows the common table; seen this often, it comes first.
    static let trustedCount = 2

    public init(learned: LearnedPhrases = LearnedPhrases(), common: CommonPhrases? = nil) {
        self.learned = learned
        self.common = common
    }

    /// The words, best first: what the user typed after these two words, then what they typed
    /// more than once after the last word, then the common table, then what they typed once.
    public func words(after context: PhraseContext) -> [String] {
        let keys = context.keys
        let pair = keys.count == 2 ? learned.next(after: keys[0]).map(\.word) : []
        let single = learned.next(after: keys[keys.count - 1])
        let trusted = single.filter { $0.count >= Self.trustedCount }.map(\.word)
        let once = single.filter { $0.count < Self.trustedCount }.map(\.word)
        let bundled = common?.next(after: keys[keys.count - 1]) ?? []
        var seen: Set<String> = []
        return (pair + trusted + bundled + once)
            .filter { seen.insert($0.lowercased()).inserted }
            .prefix(Self.count)
            .map { $0 }
    }

    /// The predictions to show at the end of `before`, cased as the field's auto-capitalization
    /// would type them; empty mid-word and where no next word fits. With `atSentenceStart` false,
    /// none at the start of a sentence or an empty field, where the strip names the user's slot.
    public func predictions(before: String, capitalization: AutoCapitalization.Mode, atSentenceStart: Bool = true) -> [String] {
        guard let context = PhraseContext(before: before), atSentenceStart || context != .sentenceStart else { return [] }
        let ahead = before + Self.spaceNeeded(before: before)
        return words(after: context).map { Self.cased($0, mode: capitalization, before: ahead) }
    }

    /// What tapping `word` inserts: a space first if the cursor follows punctuation, then the word
    /// and a space.
    public static func insertion(of word: String, before: String) -> String {
        spaceNeeded(before: before) + word + " "
    }

    /// A space when the cursor follows punctuation or a word, so a next word never runs into it.
    /// None at the start, after whitespace, just inside an opening bracket or quote, or after
    /// Chinese or Japanese text, which doesn't separate words with spaces.
    public static func spaceNeeded(before: String) -> String {
        guard let last = before.last, !last.isWhitespace, !opensText(last, after: before.dropLast().last),
              !writesWithoutSpaces(last)
        else { return "" }
        return " "
    }

    /// Han, Hiragana, Katakana, CJK punctuation and full-width forms.
    public static func writesWithoutSpaces(_ character: Character) -> Bool {
        guard let scalar = character.unicodeScalars.first else { return false }
        switch scalar.value {
        case 0x3000...0x303F, 0x3040...0x30FF, 0x31F0...0x31FF, 0xFF00...0xFFEF: return true
        default: return scalar.properties.isIdeographic
        }
    }

    /// Brackets and curly quotes say which way they face. A straight quote opens when it starts
    /// the text or follows whitespace or another opener.
    private static func opensText(_ character: Character, after previous: Character?) -> Bool {
        if "([{\u{201C}\u{2018}\u{201E}\u{00AB}\u{00BF}\u{00A1}\u{300C}\u{300E}".contains(character) { return true }
        guard character == "\"" || character == "'" else { return false }
        guard let previous else { return true }
        return previous.isWhitespace || "([{".contains(previous)
    }

    static func cased(_ word: String, mode: AutoCapitalization.Mode, before: String) -> String {
        if mode == .allCharacters { return word.uppercased() }
        guard AutoCapitalization.shouldCapitalize(mode: mode, before: before), let first = word.first else { return word }
        return first.uppercased() + word.dropFirst()
    }
}

/// Where the learned next words live: one JSON file in the App Group, written by the keyboard and
/// removed by the app's Reset learned words.
public struct LearnedPhrasesFile: Sendable {
    public let url: URL

    public init(url: URL) {
        self.url = url
    }

    /// Nil when the App Group is unreachable, as it is to a keyboard without Full Access.
    public static var shared: LearnedPhrasesFile? {
        AppGroup.containerURL().map { LearnedPhrasesFile(url: $0.appending(path: "Keyboard/learned-phrases.json")) }
    }

    /// An unreadable file, or one written before the latest reset, reads as nothing learned.
    public func read(resetToken: Int) -> LearnedPhrases {
        let stored = (try? Data(contentsOf: url)).flatMap { try? JSONDecoder().decode(LearnedPhrases.self, from: $0) }
        guard let stored, stored.resetToken == resetToken else { return LearnedPhrases(resetToken: resetToken) }
        return stored
    }

    public func write(_ learned: LearnedPhrases) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try JSONEncoder().encode(learned).write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }

    public func clear() {
        try? FileManager.default.removeItem(at: url)
    }
}

/// One keyboard process's side of Settings' Reset learned words. The app raises a token in the
/// App Group; every process, whenever it appears, drops a model learned before the latest token.
/// A process that was alive at the reset can't write its old model back, since the file read
/// ignores a model stamped with an older token.
public struct LearnedPhrasesReset: Sendable {
    /// The token this process last applied; nil until it first looks.
    public private(set) var applied: Int?

    public init() {}

    /// Returns true when `learned` was dropped.
    @discardableResult
    public mutating func apply(token: Int, to learned: inout LearnedPhrases) -> Bool {
        guard applied != token else { return false }
        applied = token
        guard learned.resetToken != token else { return false }
        learned = LearnedPhrases(resetToken: token)
        return true
    }
}
