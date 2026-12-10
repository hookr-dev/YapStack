import Foundation

/// A Unicode emoji version, such as 15.1: the release that added an emoji.
public struct EmojiVersion: Comparable, Hashable, Sendable, CustomStringConvertible {
    public let major: Int
    public let minor: Int

    public init(_ major: Int, _ minor: Int = 0) {
        self.major = major
        self.minor = minor
    }

    init?(_ text: Substring) {
        let parts = text.split(separator: ".")
        guard let major = parts.first.flatMap({ Int($0) }) else { return nil }
        self.init(major, parts.count > 1 ? Int(parts[1]) ?? 0 : 0)
    }

    public static func < (a: EmojiVersion, b: EmojiVersion) -> Bool {
        (a.major, a.minor) < (b.major, b.minor)
    }

    public var description: String { "\(major).\(minor)" }

    /// The newest emoji the iOS release draws, from the release that first shipped each emoji
    /// version. A release newer than the table gets the last row's version until a row is added, so
    /// an emoji never shows as a blank box.
    public static func supported(byIOS version: OperatingSystemVersion) -> EmojiVersion {
        let release = (version.majorVersion, version.minorVersion)
        return iOSReleases.last { release >= ($0.major, $0.minor) }?.emoji ?? iOSReleases[0].emoji
    }

    static let iOSReleases: [(major: Int, minor: Int, emoji: EmojiVersion)] = [
        (26, 0, EmojiVersion(16)),
        (26, 4, EmojiVersion(17)),
    ]
}

/// Apple's emoji categories, in its category bar's order. Frequently used comes before them and is
/// the user's own, so it isn't one.
public enum EmojiCategory: Int, CaseIterable, Sendable {
    case smileysAndPeople, animalsAndNature, foodAndDrink, activity, travelAndPlaces, objects, symbols, flags

    public var title: String {
        switch self {
        case .smileysAndPeople: "Smileys & People"
        case .animalsAndNature: "Animals & Nature"
        case .foodAndDrink: "Food & Drink"
        case .activity: "Activity"
        case .travelAndPlaces: "Travel & Places"
        case .objects: "Objects"
        case .symbols: "Symbols"
        case .flags: "Flags"
        }
    }
}

public struct Emoji: Hashable, Sendable {
    public let glyph: String
    /// CLDR's short name, which VoiceOver reads.
    public let name: String
    public let keywords: [String]
    public let category: EmojiCategory
    /// The five skin tones, lightest first, when the emoji takes them.
    public let tones: [String]

    public var takesTones: Bool { !tones.isEmpty }
}

/// The bundled emoji (`YapKeyboard/emoji-en.tsv`, made by `scripts/emoji-data.py`), without those
/// the running iOS can't draw. Built on demand and dropped when the keyboard no longer needs it.
public struct EmojiCatalog: Sendable {
    public let emoji: [Emoji]
    /// Every glyph, tones included, to its emoji's index.
    private let byGlyph: [String: Int]
    /// Every lowercase name or keyword to the emoji it names, best first.
    private let byWord: [String: [Int]]
    private let byCategory: [EmojiCategory: [Emoji]]

    /// - Parameter supported: the newest emoji version to keep. An emoji whose tones are newer keeps
    ///   only its default.
    public init(text: String, supported: EmojiVersion) {
        var emoji: [Emoji] = []
        var byGlyph: [String: Int] = [:]
        for line in text.split(separator: "\n", omittingEmptySubsequences: true) {
            let fields = line.split(separator: "\t", omittingEmptySubsequences: false)
            guard fields.count >= 7, let rawCategory = Int(fields[1]), let category = EmojiCategory(rawValue: rawCategory),
                  let version = EmojiVersion(fields[2]), version <= supported else { continue }
            let toneVersion = EmojiVersion(fields[6]) ?? version
            let tones = toneVersion <= supported ? fields[5].split(separator: " ").map(String.init) : []
            let item = Emoji(
                glyph: String(fields[0]), name: String(fields[3]),
                keywords: fields[4].split(separator: "|").map(String.init), category: category, tones: tones
            )
            for glyph in [item.glyph] + tones { byGlyph[glyph] = emoji.count }
            emoji.append(item)
        }
        var byWord: [String: [Int]] = [:]
        for (index, item) in emoji.enumerated() {
            for word in Set([item.name.lowercased()] + item.keywords) { byWord[word, default: []].append(index) }
        }
        self.emoji = emoji
        self.byGlyph = byGlyph
        self.byWord = byWord
        byCategory = Dictionary(grouping: emoji, by: \.category)
    }

    public init?(contentsOf url: URL, supported: EmojiVersion) {
        guard let text = try? String(contentsOf: url, encoding: .utf8) else { return nil }
        self.init(text: text, supported: supported)
    }

    /// The emoji a glyph shows, whichever tone it has.
    public func emoji(for glyph: String) -> Emoji? {
        byGlyph[glyph].map { emoji[$0] }
    }

    /// The emoji the suggestion bar offers for a typed word: one named by it, then one with it in
    /// its name, then one with it as a keyword. Words under three letters ("on", "up") name too much
    /// to be worth a slot.
    public func suggestion(for word: String) -> Emoji? {
        let word = word.lowercased()
        guard word.count >= 3, let matches = byWord[word] else { return nil }
        func rank(_ item: Emoji) -> Int {
            let name = item.name.lowercased()
            if name == word { return 0 }
            return name.split(separator: " ").contains { $0 == word } ? 1 : 2
        }
        return matches.map { emoji[$0] }.min { rank($0) < rank($1) }
    }

    /// Emoji whose name or keywords hold a word starting with each word of the query. The name
    /// counts before the keywords and a whole word before a prefix; then the catalog's order.
    public func search(_ query: String, limit: Int = 60) -> [Emoji] {
        let terms = query.lowercased().split(whereSeparator: \.isWhitespace)
        guard !terms.isEmpty else { return [] }
        let phrase = terms.joined(separator: " ")
        var results: [(rank: Int, index: Int)] = []
        for (index, item) in emoji.enumerated() {
            let name = item.name.lowercased()
            let nameWords = name.split(separator: " ")
            let words = nameWords + item.keywords.flatMap { $0.split(separator: " ") }
            func all(_ words: [Substring], _ match: (Substring, Substring) -> Bool) -> Bool {
                terms.allSatisfy { term in words.contains { match($0, term) } }
            }
            guard all(words, { $0.hasPrefix($1) }) else { continue }
            let rank = if name == phrase { 0 }
                else if all(nameWords, ==) { 1 }
                else if all(nameWords, { $0.hasPrefix($1) }) { 2 }
                else if all(words, ==) { 3 }
                else { 4 }
            results.append((rank, index))
        }
        return results.sorted { ($0.rank, $0.index) < ($1.rank, $1.index) }.prefix(limit).map { emoji[$0.index] }
    }

    public func emoji(in category: EmojiCategory) -> [Emoji] {
        byCategory[category] ?? []
    }
}
