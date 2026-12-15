import Foundation

/// Frequently used emoji, most used first. Each use fades every earlier score a little, so what was
/// used often long ago gives way to what is used now. Capped, so the list never grows.
public struct EmojiRecents: Codable, Equatable, Sendable {
    public struct Entry: Codable, Equatable, Sendable {
        public let glyph: String
        public var score: Double
    }

    public static let capacity = 30
    static let fade = 0.9

    public private(set) var entries: [Entry] = []

    public init() {}

    public var glyphs: [String] { entries.map(\.glyph) }

    /// Counts one use of the glyph as inserted, tone included.
    public mutating func use(_ glyph: String) {
        for index in entries.indices { entries[index].score *= Self.fade }
        if let index = entries.firstIndex(where: { $0.glyph == glyph }) {
            entries[index].score += 1
        } else {
            entries.append(Entry(glyph: glyph, score: 1))
        }
        // Stable, so a tie keeps the earlier entry, which was used more recently or more often.
        entries = entries.enumerated().sorted { ($1.element.score, $0.offset) < ($0.element.score, $1.offset) }.map(\.element)
        if entries.count > Self.capacity { entries.removeLast(entries.count - Self.capacity) }
    }
}

/// The skin tone chosen for each emoji that takes one, keyed by its default glyph. 0 is the default.
public struct EmojiSkinTones: Codable, Equatable, Sendable {
    public private(set) var chosen: [String: Int] = [:]

    public init() {}

    public func glyph(for emoji: Emoji) -> String {
        guard let tone = chosen[emoji.glyph], tone > 0, tone <= emoji.tones.count else { return emoji.glyph }
        return emoji.tones[tone - 1]
    }

    /// Remembers which of the emoji's glyphs was picked: its default or one of its tones.
    public mutating func choose(_ glyph: String, of emoji: Emoji) {
        let tone = emoji.tones.firstIndex(of: glyph).map { $0 + 1 } ?? 0
        chosen[emoji.glyph] = tone == 0 ? nil : tone
    }
}

/// Where the keyboard keeps its emoji history: the App Group with Full Access, the keyboard's own
/// defaults without it, as the face is kept.
public struct EmojiUsageStore {
    private let defaults: [UserDefaults]
    static let recentsKey = "emojiRecents"
    static let tonesKey = "emojiSkinTones"

    /// `defaults` in reading order; every write goes to all of them.
    public init(defaults: [UserDefaults]) {
        self.defaults = defaults
    }

    public var recents: EmojiRecents {
        get { read(Self.recentsKey) ?? EmojiRecents() }
        nonmutating set { write(newValue, Self.recentsKey) }
    }

    public var tones: EmojiSkinTones {
        get { read(Self.tonesKey) ?? EmojiSkinTones() }
        nonmutating set { write(newValue, Self.tonesKey) }
    }

    private func read<T: Decodable>(_ key: String) -> T? {
        defaults.lazy.compactMap { $0.data(forKey: key) }.first.flatMap { try? JSONDecoder().decode(T.self, from: $0) }
    }

    private func write<T: Encodable>(_ value: T, _ key: String) {
        guard let data = try? JSONEncoder().encode(value) else { return }
        for store in defaults { store.set(data, forKey: key) }
    }
}
