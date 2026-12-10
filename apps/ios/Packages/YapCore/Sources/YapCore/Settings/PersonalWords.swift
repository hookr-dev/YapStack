import Foundation

/// A word the user spells their own way, and what speech recognition hears instead. The desktop's
/// `PersonalWord`; polish writes `spelling` wherever it hears the spelling or a sounds-like phrase.
public struct PersonalWord: Codable, Identifiable, Equatable, Sendable {
    public var id: String
    public var spelling: String
    public var soundsLike: [String]

    public init(id: String = UUID().uuidString, spelling: String, soundsLike: [String] = []) {
        self.id = id
        self.spelling = spelling
        self.soundsLike = soundsLike
    }

    /// The desktop's cap.
    public static let limit = 500

    /// Splits the comma-separated "sounds like" field into phrases, dropping blanks and repeats,
    /// as the desktop's `parseSoundsLike` does.
    public static func parseSoundsLike(_ text: String) -> [String] {
        var phrases: [String] = []
        for raw in text.split(separator: ",", omittingEmptySubsequences: false) {
            let phrase = raw.split(whereSeparator: \.isWhitespace).joined(separator: " ")
            guard !phrase.isEmpty else { continue }
            if !phrases.contains(where: { $0.compare(phrase, options: .caseInsensitive) == .orderedSame }) {
                phrases.append(phrase)
            }
        }
        return phrases
    }

    /// `Settings/personal-words.json` in the App Group. The app writes it; the keyboard reads it.
    public static func sharedFile() -> SharedFile<[PersonalWord]>? {
        AppGroup.containerURL().map {
            SharedFile(url: $0.appending(path: "Settings/personal-words.json", directoryHint: .notDirectory))
        }
    }
}
