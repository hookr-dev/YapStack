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
    /// How long the captured audio was, pauses in speech included, which is what the desktop
    /// saves. Nil when it isn't known, as in a file written before the length was kept.
    public let duration: TimeInterval?

    public init(
        id: UUID = UUID(), slotID: String, slotName: String, raw: String, output: String,
        aiPrompt: String?, aiRewrote: Bool, createdAt: Date = Date(), duration: TimeInterval? = nil
    ) {
        self.id = id
        self.slotID = slotID
        self.slotName = slotName
        self.raw = raw
        self.output = output
        self.aiPrompt = aiPrompt
        self.aiRewrote = aiRewrote
        self.createdAt = createdAt
        self.duration = duration
    }

    /// The record of a held or finished dictation, or nil when it started in a private field or
    /// the open field is private: those leave none.
    public init?(_ input: RewriteInput, ai: AIStep, fieldNowPrivate: Bool) {
        guard !input.startedInPrivateField, !fieldNowPrivate else { return nil }
        let text = DictatedText(slotID: input.slot.id, slotName: input.slot.name, raw: input.raw, polished: input.polished, ai: ai)
        self.init(text, slot: input.slot, id: input.id, createdAt: input.createdAt, duration: input.duration)
    }

    /// The record of a dictation under `slot`, or nil for a private field, which leaves none.
    public init?(
        _ text: DictatedText, slot: DictationSlot, id: UUID = UUID(), createdAt: Date = Date(),
        duration: TimeInterval? = nil
    ) {
        if case .privateField = text.ai { return nil }
        let rewrote = if case .rewritten = text.ai { true } else { false }
        self.init(
            id: id, slotID: text.slotID, slotName: text.slotName, raw: text.raw, output: text.text,
            aiPrompt: slot.rewritesText ? slot.prompt : nil, aiRewrote: rewrote,
            createdAt: createdAt, duration: duration
        )
    }
}

/// One file per dictation in the App Group: the keyboard writes it, the app saves it to the
/// library and then deletes it. A record is named by its id, so handing it over twice can't
/// make two rows: `insert` updates the row it already has, which is how a held dictation's
/// later rewrite reaches the history. A file that won't delete is listed as drained, so a
/// dictation the user deleted from the library never comes back unless the keyboard posts a
/// newer version of it.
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
        #if os(iOS)
        let options: Data.WritingOptions = [.atomic, .completeFileProtection]
        #else
        let options: Data.WritingOptions = .atomic
        #endif
        try JSONEncoder.shared.encode(record).write(to: url(for: record.id), options: options)
        undrain(record.id)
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
        /// Records whose row was already there and now carries this version, such as a held
        /// dictation rewritten later.
        public var updated: [DictationRecord] = []
        /// Records whose insert threw; their files stay for the next drain.
        public var failed = 0
    }

    /// Saves every pending record through `insert`, which returns true for a new row, then
    /// deletes its file. A record whose insert
    /// throws is skipped and kept; the rest go on. A crash between insert and delete leaves the
    /// file, and the next drain's insert ignores the id.
    public func drain(into insert: (DictationRecord) throws -> Bool) -> Report {
        var report = Report()
        for record in pending() {
            do {
                if try insert(record) { report.added.append(record) } else { report.updated.append(record) }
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

    /// A newer version of a drained record must reach the library.
    private func undrain(_ id: UUID) {
        guard var drained = drainedFile.read(), drained.contains(id) else { return }
        drained.removeAll { $0 == id }
        try? drainedFile.write(drained)
    }

    private var drainedFile: SharedFile<[UUID]> {
        SharedFile(url: directory.appending(path: "drained.json", directoryHint: .notDirectory))
    }

    private func url(for id: UUID) -> URL {
        directory.appending(path: "\(id.uuidString).json", directoryHint: .notDirectory)
    }
}

/// Counts runs in a row that had a failure. It reports once, on the run that reaches `threshold`,
/// so one bad run stays quiet and a lasting one is said once until a clean run resets it.
public struct ConsecutiveFailures: Equatable, Sendable {
    public let threshold: Int
    public private(set) var count = 0

    public init(threshold: Int = 2) {
        self.threshold = threshold
    }

    /// Records one run. True only for the run whose failure makes `threshold` in a row.
    public mutating func record(failed: Bool) -> Bool {
        count = failed ? count + 1 : 0
        return count == threshold
    }
}
