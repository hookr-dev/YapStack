import Foundation
import os

/// A finished dictation, as the keyboard hands it to the app for `dictation_history`.
public struct DictationRecord: Codable, Equatable, Sendable {
    public let id: UUID
    public let slotID: String
    public let slotName: String
    /// The words as heard.
    public let raw: String
    /// What was inserted.
    public let output: String
    /// The slot's instructions whenever its AI was on, as the desktop stores them.
    public let aiPrompt: String?
    /// True only when the AI actually rewrote the text.
    public let aiRewrote: Bool
    public let createdAt: Date

    public init(
        id: UUID = UUID(), slotID: String, slotName: String, raw: String, output: String,
        aiPrompt: String?, aiRewrote: Bool, createdAt: Date = Date()
    ) {
        self.id = id
        self.slotID = slotID
        self.slotName = slotName
        self.raw = raw
        self.output = output
        self.aiPrompt = aiPrompt
        self.aiRewrote = aiRewrote
        self.createdAt = createdAt
    }

    /// The record of a dictation under `slot`, or nil for a private field, which leaves none.
    public init?(_ text: DictatedText, slot: DictationSlot, id: UUID = UUID(), createdAt: Date = Date()) {
        if case .privateField = text.ai { return nil }
        let rewrote = if case .rewritten = text.ai { true } else { false }
        let prompt = slot.prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        self.init(
            id: id, slotID: text.slotID, slotName: text.slotName, raw: text.raw, output: text.text,
            aiPrompt: slot.model != .off && !prompt.isEmpty ? slot.prompt : nil, aiRewrote: rewrote,
            createdAt: createdAt
        )
    }
}

/// One file per dictation in the App Group: the keyboard writes it, the app saves it to the
/// library and then deletes it. A record is named by its id, so handing it over twice can't
/// make two rows (`insert` must ignore an id it already has). A file that won't delete is listed
/// as drained, so a dictation the user deleted from the library never comes back.
public struct DictationOutbox: Sendable {
    public let directory: URL
    let remove: @Sendable (URL) throws -> Void

    public init(directory: URL, remove: @escaping @Sendable (URL) throws -> Void = { try FileManager.default.removeItem(at: $0) }) {
        self.directory = directory
        self.remove = remove
    }

    public static func shared() -> DictationOutbox? {
        AppGroup.containerURL().map { DictationOutbox(directory: $0.appending(path: "Dictations", directoryHint: .isDirectory)) }
    }

    private static let log = Logger(subsystem: "dev.yapstack.app", category: "dictation-outbox")

    /// Writes the record readable only while the iPhone is unlocked, in a folder kept out of backups.
    public func post(_ record: DictationRecord) throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        var folder = directory
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? folder.setResourceValues(values)
        try JSONEncoder.shared.encode(record).write(to: url(for: record.id), options: [.atomic, .completeFileProtection])
    }

    /// Oldest first, without the drained. Files that can't be decoded, or can't be read while the
    /// iPhone is locked, stay for a later drain.
    public func pending() -> [DictationRecord] {
        let drained = Set(drainedFile.read() ?? [])
        let files = (try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)) ?? []
        return files.filter { $0.pathExtension == "json" && $0 != drainedFile.url }
            .compactMap { SharedFile<DictationRecord>(url: $0).read() }
            .filter { !drained.contains($0.id) }
            .sorted { $0.createdAt < $1.createdAt }
    }

    public struct Report: Sendable {
        /// The records `insert` saved for the first time, oldest first.
        public var added: [DictationRecord] = []
        /// Records whose insert threw; their files stay for the next drain.
        public var failed = 0
    }

    /// Saves every pending record through `insert`, then deletes its file. A record whose insert
    /// throws is skipped and kept; the rest go on. A crash between insert and delete leaves the
    /// file, and the next drain's insert ignores the id.
    public func drain(into insert: (DictationRecord) throws -> Bool) -> Report {
        var report = Report()
        for record in pending() {
            do {
                if try insert(record) { report.added.append(record) }
            } catch {
                report.failed += 1
                Self.log.error("Dictation \(record.id.uuidString, privacy: .public) not saved yet")
                continue
            }
            delete(record.id)
        }
        return report
    }

    /// Deletes the record's file, trying twice. If it stays, its id is listed as drained.
    private func delete(_ id: UUID) {
        let file = url(for: id)
        if (try? remove(file)) != nil || (try? remove(file)) != nil { return }
        Self.log.error("Dictation \(id.uuidString, privacy: .public) saved but its file stays")
        var drained = drainedFile.read() ?? []
        drained.append(id)
        try? drainedFile.write(Array(drained.suffix(500)))
    }

    private var drainedFile: SharedFile<[UUID]> {
        SharedFile(url: directory.appending(path: "drained.json", directoryHint: .notDirectory))
    }

    private func url(for id: UUID) -> URL {
        directory.appending(path: "\(id.uuidString).json", directoryHint: .notDirectory)
    }
}
