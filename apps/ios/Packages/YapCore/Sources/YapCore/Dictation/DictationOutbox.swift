import Foundation

/// A finished dictation, as the keyboard hands it to the app for `dictation_history`.
public struct DictationRecord: Codable, Equatable, Sendable {
    public let id: UUID
    public let slotID: String
    public let slotName: String
    /// The words as heard.
    public let raw: String
    /// What was inserted.
    public let output: String
    /// The slot's instructions when its AI rewrote the text, else nil.
    public let aiPrompt: String?
    public let createdAt: Date

    public init(id: UUID = UUID(), slotID: String, slotName: String, raw: String, output: String, aiPrompt: String?, createdAt: Date = Date()) {
        self.id = id
        self.slotID = slotID
        self.slotName = slotName
        self.raw = raw
        self.output = output
        self.aiPrompt = aiPrompt
        self.createdAt = createdAt
    }

    /// The record of an inserted dictation. `prompt` is the slot's instructions.
    public init(_ text: DictatedText, prompt: String, createdAt: Date = Date()) {
        let rewritten = if case .rewritten = text.ai { true } else { false }
        self.init(
            slotID: text.slotID, slotName: text.slotName, raw: text.raw, output: text.text,
            aiPrompt: rewritten ? prompt : nil, createdAt: createdAt
        )
    }
}

/// One file per dictation in the App Group: the keyboard writes it, the app saves it to the
/// library and then deletes it. A record is named by its id, so handing it over twice can't
/// make two rows (`insert` must ignore an id it already has).
public struct DictationOutbox: Sendable {
    public let directory: URL

    public init(directory: URL) {
        self.directory = directory
    }

    public static func shared() -> DictationOutbox? {
        AppGroup.containerURL().map { DictationOutbox(directory: $0.appending(path: "Dictations", directoryHint: .isDirectory)) }
    }

    public func post(_ record: DictationRecord) throws {
        try SharedFile<DictationRecord>(url: url(for: record.id)).write(record)
    }

    /// Oldest first. Files that can't be decoded are left for a later version to read.
    public func pending() -> [DictationRecord] {
        let files = (try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)) ?? []
        return files.filter { $0.pathExtension == "json" }
            .compactMap { SharedFile<DictationRecord>(url: $0).read() }
            .sorted { $0.createdAt < $1.createdAt }
    }

    /// Saves every pending record through `insert`, then deletes its file. A crash between the two
    /// leaves the file, and the next drain's insert ignores the id. Returns how many were new.
    @discardableResult
    public func drain(into insert: (DictationRecord) throws -> Bool) rethrows -> Int {
        var added = 0
        for record in pending() {
            if try insert(record) { added += 1 }
            try? FileManager.default.removeItem(at: url(for: record.id))
        }
        return added
    }

    private func url(for id: UUID) -> URL {
        directory.appending(path: "\(id.uuidString).json", directoryHint: .notDirectory)
    }
}
