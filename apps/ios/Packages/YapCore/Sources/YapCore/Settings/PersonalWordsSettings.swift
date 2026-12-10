import Foundation
import Observation

/// The personal words on this iPhone. Only the app writes them; the keyboard reads the same file
/// for every dictation. An unreadable file is never saved over.
@Observable @MainActor
public final class PersonalWordsSettings {
    public private(set) var words: [PersonalWord]
    @ObservationIgnored private let file: SharedFile<[PersonalWord]>?

    /// A nil file keeps the words in memory, for tests and screenshots.
    public init(file: SharedFile<[PersonalWord]>?) {
        switch file?.load() {
        case nil, .absent: (words, self.file) = ([], file)
        case let .value(words): (self.words, self.file) = (words, file)
        case .unreadable: (words, self.file) = ([], nil)
        }
    }

    public var isFull: Bool { words.count >= PersonalWord.limit }

    /// Adds a word, or updates the one with that id. Blank spellings are refused.
    @discardableResult
    public func save(_ word: PersonalWord) -> Bool {
        var word = word
        word.spelling = word.spelling.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !word.spelling.isEmpty else { return false }
        if let index = words.firstIndex(where: { $0.id == word.id }) {
            words[index] = word
        } else {
            guard !isFull else { return false }
            words.append(word)
        }
        persist()
        return true
    }

    public func remove(_ ids: some Sequence<String>) {
        let ids = Set(ids)
        words.removeAll { ids.contains($0.id) }
        persist()
    }

    private func persist() {
        try? file?.write(words)
    }
}
