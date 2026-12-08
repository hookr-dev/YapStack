import Foundation

/// What the keyboard knows about the word before the cursor, gathered from the system spell
/// checker and the user's lexicon.
public struct WordEvidence: Equatable, Sendable {
    public var typed: String
    /// The system spell checker, a contact name, or a word the user taught the checker accepts the
    /// word as typed.
    public var isKnown: Bool
    /// The system spell checker's guesses, best first.
    public var guesses: [String]
    /// Words that start with `typed`, best first.
    public var completions: [String]
    /// The user's text replacement for `typed`.
    public var replacement: String?

    public init(typed: String, isKnown: Bool, guesses: [String] = [], completions: [String] = [], replacement: String? = nil) {
        self.typed = typed
        self.isKnown = isKnown
        self.guesses = guesses
        self.completions = completions
        self.replacement = replacement
    }
}

/// Decides the suggestions for the typed word and whether space replaces it, as Apple's keyboard
/// does: a confident correction goes in on space or punctuation, anything less is only offered.
///
/// Candidates are the system checker's guesses plus every word one edit away in the frequency list.
/// Each is scored by how common it is (log10 of its count) minus how unlikely the typo is: a
/// neighbouring key, a swapped pair or a doubled letter costs less than an arbitrary edit.
public struct Autocorrector: Sendable {
    public let frequencies: WordFrequencies?

    public init(frequencies: WordFrequencies?) {
        self.frequencies = frequencies
    }

    /// Each point of typo cost outweighs this many orders of magnitude of word frequency.
    static let costWeight = 2.5
    /// The prior for a system guess the frequency list doesn't have: a real but rare word.
    static let unlistedPrior = 2.0

    /// - Parameters:
    ///   - before: the document text before the cursor, ending with `evidence.typed`.
    ///   - rejected: lowercased words the user kept as typed this session.
    ///   - autoApplies: false when the document isn't in English: suggestions only.
    ///   - correctsSpelling: false when Autocorrect is off: only the user's text replacements apply.
    ///   - original: what was typed before `evidence.typed` was a correction, offered to put back.
    public func slots(
        for evidence: WordEvidence, before: String, rejected: Set<String> = [], autoApplies: Bool = true,
        correctsSpelling: Bool = true, original: String? = nil
    ) -> SuggestionSlots {
        let typed = evidence.typed
        guard !typed.isEmpty else { return .empty }
        let lower = typed.lowercased()
        let known = evidence.isKnown || frequencies?.contains(lower) == true
        let candidates = known ? [] : rank(typed: lower, guesses: evidence.guesses)
        let mayApply = autoApplies && original == nil && !rejected.contains(lower) && Self.mayAutoApply(typed: typed, before: before)
        let autocorrection: String? = if !mayApply {
            nil
        } else if let replacement = evidence.replacement {
            replacement
        } else if !correctsSpelling {
            nil
        } else if let contraction = Self.contractions[lower] {
            contraction
        } else if let best = candidates.first, isConfident(best, typed: lower) {
            best.word
        } else {
            nil
        }
        return SuggestionSlots.arrange(
            typed: typed,
            corrections: [evidence.replacement, Self.contractions[lower]].compactMap { $0 } + candidates.map(\.word),
            completions: evidence.completions,
            autocorrection: autocorrection,
            original: original
        )
    }

    struct Candidate: Equatable {
        let word: String
        let isListed: Bool
        let cost: Double
        let score: Double
    }

    /// Candidates keep the system checker's spelling ("John"); the list's words are lowercase.
    func rank(typed: String, guesses: [String]) -> [Candidate] {
        var spellings: [String: String] = [:]
        for guess in guesses { spellings[guess.lowercased()] = spellings[guess.lowercased()] ?? guess }
        for word in frequencies?.wordsOneEditAway(from: typed) ?? [] { spellings[word] = spellings[word] ?? word }
        spellings[typed] = nil
        return spellings
            .map { lower, word in
                let cost = TypoCost.between(typed: typed, intended: lower)
                let prior = frequencies?.log10Count(lower) ?? Self.unlistedPrior
                return Candidate(word: word, isListed: frequencies?.contains(lower) == true, cost: cost,
                                 score: prior - Self.costWeight * cost)
            }
            .sorted { ($0.score, $1.word) > ($1.score, $0.word) }
    }

    /// Short words allow only one slip (a neighbouring key, a swap, a doubled letter): any other
    /// edit to a word of four letters or fewer is as likely slang or another language ("rn", "hola").
    static func allowedCost(length: Int) -> Double {
        switch length {
        case ..<2: 0
        case 2...4: TypoCost.transposition
        case 5...6: 1.5
        default: 2
        }
    }

    func isConfident(_ candidate: Candidate, typed: String) -> Bool {
        // Until the list is loaded the ranking is the checker's alone: offer, don't apply.
        guard frequencies != nil, candidate.cost <= Self.allowedCost(length: typed.count) else { return false }
        // A word the frequency list lacks came only from the system checker: take it on a single slip.
        return candidate.isListed || candidate.cost <= 1
    }

    /// Never replace by itself a capitalised word mid-sentence (a name), a lone letter, a word with
    /// digits, accents or letters outside English (another language), a word with a letter typed
    /// three times ("sooo"), or part of an address, handle, path or number.
    static func mayAutoApply(typed: String, before: String) -> Bool {
        guard typed.count > 1 || typed == "i",
              typed.lowercased().allSatisfy({ ("a"..."z").contains($0) || $0 == "'" || $0 == "’" }),
              !hasRepeatedRun(typed)
        else { return false }
        let beforeWord = String(before.dropLast(typed.count))
        if let first = typed.first, first.isUppercase, !AutoCapitalization.startsSentence(beforeWord) { return false }
        let token = beforeWord.reversed().prefix(while: { !$0.isWhitespace })
        return !token.contains(where: { $0.isNumber || "@/:.#_\\-".contains($0) })
    }

    static func hasRepeatedRun(_ word: String) -> Bool {
        let letters = Array(word.lowercased())
        return letters.indices.dropFirst(2).contains { letters[$0] == letters[$0 - 1] && letters[$0] == letters[$0 - 2] }
    }

    /// Missing apostrophes Apple's keyboard restores, including "cant" and "wont", which are words
    /// but rarely meant. "ill", "id", "its", "were", "well", "shell", "hell" and "lets" are left alone.
    static let contractions: [String: String] = [
        "i": "I", "im": "I'm", "ive": "I've",
        "dont": "don't", "doesnt": "doesn't", "didnt": "didn't", "cant": "can't", "wont": "won't",
        "isnt": "isn't", "arent": "aren't", "wasnt": "wasn't", "werent": "weren't",
        "havent": "haven't", "hasnt": "hasn't", "hadnt": "hadn't",
        "couldnt": "couldn't", "shouldnt": "shouldn't", "wouldnt": "wouldn't", "mustnt": "mustn't",
        "youre": "you're", "youve": "you've", "youll": "you'll", "youd": "you'd",
        "theyre": "they're", "theyve": "they've", "theyll": "they'll",
        "thats": "that's", "whats": "what's", "wheres": "where's", "theres": "there's",
        "hows": "how's", "whos": "who's", "weve": "we've", "itll": "it'll", "shes": "she's",
    ]
}

/// A correction space or punctuation made, followed until the user moves on. Like Apple's keyboard,
/// the first backspace after it deletes the separator as usual, and then the left slot offers the
/// word as typed; tapping it puts the word back. Each phase holds the document as the keyboard left
/// it, and is dropped as soon as the document differs, so a correction is never undone anywhere
/// else.
public struct AutocorrectSession: Equatable, Sendable {
    public struct Correction: Equatable, Sendable {
        public let typed: String
        public let corrected: String
        /// What followed: a space, punctuation or a newline.
        public let separator: String

        public init(typed: String, corrected: String, separator: String) {
            self.typed = typed
            self.corrected = corrected
            self.separator = separator
        }
    }

    enum Phase: Equatable, Sendable {
        case idle
        /// The correction and its separator are in, the cursor after them.
        case corrected(Correction, DocumentContext)
        /// Backspace took the separator; the cursor is at the end of the corrected word.
        case offeringOriginal(Correction, DocumentContext)
    }

    private(set) var phase: Phase = .idle
    /// Lowercased words the user kept as typed: never corrected again this session.
    public private(set) var rejected: Set<String> = []

    public init() {}

    /// The correction and its separator are in; `context` is the document now.
    public mutating func corrected(_ correction: Correction, now context: DocumentContext) {
        phase = .corrected(correction, context)
    }

    /// Backspace took the document from `before` to `after`. Only a single backspace straight after a
    /// correction, removing just its separator, offers the original; anything else moves on, so
    /// holding delete never reverts.
    public mutating func backspaced(from before: DocumentContext, to after: DocumentContext) {
        guard case let .corrected(correction, snapshot) = phase, snapshot == before,
              after.before == String(before.before.dropLast(correction.separator.count)), after.after == before.after
        else {
            phase = .idle
            return
        }
        phase = .offeringOriginal(correction, after)
    }

    /// The document changed: keep following only if it is still exactly as the keyboard left it.
    public mutating func observe(_ context: DocumentContext) {
        switch phase {
        case let .corrected(_, snapshot), let .offeringOriginal(_, snapshot):
            if snapshot != context { phase = .idle }
        case .idle:
            break
        }
    }

    /// Any other key moves on.
    public mutating func settle() {
        phase = .idle
    }

    /// The word as typed, to offer while the cursor is still at the end of its correction.
    public func original(at context: DocumentContext) -> Correction? {
        guard case let .offeringOriginal(correction, snapshot) = phase, snapshot == context else { return nil }
        return correction
    }

    /// Tapping the offered original: put it back with a space, as picking any slot does. The
    /// document matching the snapshot is what makes deleting the correction safe; a correction may
    /// be several words ("a lot"), so it isn't checked as the current word.
    public mutating func revert(at context: DocumentContext) -> WordEdit? {
        defer { phase = .idle }
        guard let correction = original(at: context), context.before.hasSuffix(correction.corrected) else { return nil }
        return WordEdit(deleteCount: correction.corrected.count, insert: correction.typed + " ")
    }

    /// The user chose their own spelling. Returns whether to teach it to the spell checker: only a
    /// word the checker doesn't already know is worth remembering past this session.
    public mutating func keep(_ word: String, isKnown: Bool) -> Bool {
        rejected.insert(word.lowercased())
        return !isKnown
    }

    /// The characters that end a word and apply a pending correction.
    public static func endsWord(_ text: String) -> Bool {
        text.count == 1 && " \n.,!?;:)\"”".contains(text)
    }
}

/// How unlikely it is that someone meaning `intended` typed `typed`: a weighted Damerau-Levenshtein
/// distance on the QWERTY layout. Lowercase in, lowercase compared.
public enum TypoCost: Sendable {
    static let neighbourSubstitution = 0.5
    static let substitution = 1.0
    static let transposition = 0.6
    static let insertionOrDeletion = 1.0
    /// A letter typed twice or once too few: "occured", "helllo".
    static let doubling = 0.5
    /// A missing apostrophe or space: "dont", "alot".
    static let separator = 0.3

    public static func between(typed: String, intended: String) -> Double {
        let a = Array(typed), b = Array(intended)
        if a.isEmpty || b.isEmpty { return Double(max(a.count, b.count)) * insertionOrDeletion }
        var d = [[Double]](repeating: [Double](repeating: 0, count: b.count + 1), count: a.count + 1)
        for i in 0...a.count { d[i][0] = Double(i) * insertionOrDeletion }
        for j in 0...b.count { d[0][j] = Double(j) * insertionOrDeletion }
        for i in 1...a.count {
            for j in 1...b.count {
                let substitute = a[i - 1] == b[j - 1] ? 0 : substitutionCost(a[i - 1], b[j - 1])
                var best = min(
                    d[i - 1][j] + extraCost(a[i - 1], after: i > 1 ? a[i - 2] : nil),
                    d[i][j - 1] + extraCost(b[j - 1], after: j > 1 ? b[j - 2] : nil),
                    d[i - 1][j - 1] + substitute
                )
                if i > 1, j > 1, a[i - 1] == b[j - 2], a[i - 2] == b[j - 1], a[i - 1] != a[i - 2] {
                    best = min(best, d[i - 2][j - 2] + transposition)
                }
                d[i][j] = best
            }
        }
        return d[a.count][b.count]
    }

    private static func extraCost(_ character: Character, after previous: Character?) -> Double {
        if character == "'" || character == " " { return separator }
        return character == previous ? doubling : insertionOrDeletion
    }

    private static func substitutionCost(_ x: Character, _ y: Character) -> Double {
        guard let p = position[x], let q = position[y] else { return substitution }
        let dx = p.x - q.x, dy = p.y - q.y
        return dx * dx + dy * dy <= 1.6 ? neighbourSubstitution : substitution
    }

    /// Key centres in key widths, rows offset as on the iPhone's letter keyboard.
    static let position: [Character: (x: Double, y: Double)] = {
        var map: [Character: (x: Double, y: Double)] = [:]
        for (row, (letters, offset)) in [("qwertyuiop", 0.0), ("asdfghjkl", 0.5), ("zxcvbnm", 1.5)].enumerated() {
            for (column, letter) in letters.enumerated() {
                map[letter] = (Double(column) + offset, Double(row))
            }
        }
        return map
    }()
}

/// A read-only word-frequency list: lowercase "word count" lines in byte order, memory-mapped from
/// the keyboard's bundle so its pages stay clean and off the keyboard's footprint. Only a line
/// index is built in memory, four bytes per word.
public struct WordFrequencies: @unchecked Sendable {
    private let data: Data
    private let lineStarts: [UInt32]

    public init(data: Data) {
        self.data = data
        var starts: [UInt32] = []
        data.withUnsafeBytes { (bytes: UnsafeRawBufferPointer) in
            starts.reserveCapacity(bytes.count / 14)
            var atLineStart = true
            for (offset, byte) in bytes.enumerated() {
                if atLineStart, byte != 0x0A { starts.append(UInt32(offset)) }
                atLineStart = byte == 0x0A
            }
        }
        lineStarts = starts
    }

    public init?(contentsOf url: URL) {
        guard let data = try? Data(contentsOf: url, options: .alwaysMapped) else { return nil }
        self.init(data: data)
    }

    public func contains(_ word: String) -> Bool {
        find(word) != nil
    }

    /// log10 of the word's count in the corpus, or nil when the list doesn't have it.
    public func log10Count(_ word: String) -> Double? {
        find(word).map { Foundation.log10(Double(max($0, 1))) }
    }

    /// Words in the list one deletion, transposition, substitution or insertion away.
    public func wordsOneEditAway(from word: String) -> [String] {
        let characters = Array(word)
        let alphabet = Array("abcdefghijklmnopqrstuvwxyz'")
        var edits: Set<String> = []
        for i in characters.indices {
            var deleted = characters
            deleted.remove(at: i)
            edits.insert(String(deleted))
            if i + 1 < characters.count {
                var swapped = characters
                swapped.swapAt(i, i + 1)
                edits.insert(String(swapped))
            }
            for letter in alphabet where letter != characters[i] {
                var substituted = characters
                substituted[i] = letter
                edits.insert(String(substituted))
            }
        }
        for i in 0...characters.count {
            for letter in alphabet {
                var inserted = characters
                inserted.insert(letter, at: i)
                edits.insert(String(inserted))
            }
        }
        edits.remove(word)
        return edits.filter(contains)
    }

    /// Binary search for the line whose word is `word`; returns its count.
    private func find(_ word: String) -> Int? {
        let key = Array(word.utf8)
        guard !key.isEmpty else { return nil }
        return data.withUnsafeBytes { (bytes: UnsafeRawBufferPointer) -> Int? in
            var low = 0, high = lineStarts.count - 1
            while low <= high {
                let mid = (low + high) / 2
                let start = Int(lineStarts[mid])
                var end = start
                while end < bytes.count, bytes[end] != 0x20, bytes[end] != 0x0A { end += 1 }
                let order = compare(key, bytes[start..<end])
                if order == 0 {
                    var count = 0
                    var index = end + 1
                    while index < bytes.count, bytes[index] >= 0x30, bytes[index] <= 0x39 {
                        count = count * 10 + Int(bytes[index] - 0x30)
                        index += 1
                    }
                    return count
                }
                if order < 0 { high = mid - 1 } else { low = mid + 1 }
            }
            return nil
        }
    }

    private func compare(_ key: [UInt8], _ line: Slice<UnsafeRawBufferPointer>) -> Int {
        for (k, l) in zip(key, line) where k != l {
            return k < l ? -1 : 1
        }
        return key.count == line.count ? 0 : (key.count < line.count ? -1 : 1)
    }
}
