import Foundation

/// What happened to a recording, never what was said. Events carry no free text, so a
/// transcript or title can't reach the journal.
public enum JournalEvent: Codable, Sendable, Equatable {
    case started(RecordingKind)
    case pausedByUser
    case pausedByInterruption
    case resumed
    case stopped
    case cancelled
    case foundAfterUnexpectedExit
    case microphoneDenied
    case recorderFailed
    case transcribed
    case transcriptionFailed(TranscriptionFailure)
    case speechModelUnloadedForMemory
    /// The keyboard recorded but didn't insert text, and the app took its audio.
    case pickedUpFromKeyboard

    public var phrase: String {
        switch self {
        case .started(let kind): "\(kind.title) started"
        case .pausedByUser: "Paused"
        case .pausedByInterruption: "Paused by a call or another app"
        case .resumed: "Resumed"
        case .stopped: "Stopped and saved"
        case .cancelled: "Cancelled. Audio discarded"
        case .foundAfterUnexpectedExit: "YapStack closed while recording. Audio kept"
        case .microphoneDenied: "Microphone access is off"
        case .recorderFailed: "The recorder couldn't start"
        case .transcribed: "Transcribed"
        case .transcriptionFailed(let failure): "Not transcribed. \(failure.reason)"
        case .speechModelUnloadedForMemory: "Speech recognition unloaded to free memory"
        case .pickedUpFromKeyboard: "Keyboard recording picked up. Audio kept"
        }
    }
}

public struct JournalEntry: Codable, Sendable, Equatable, Identifiable {
    public let id: UUID
    public let date: Date
    public let recordingID: UUID?
    public let event: JournalEvent

    public init(id: UUID = UUID(), date: Date, recordingID: UUID?, event: JournalEvent) {
        self.id = id
        self.date = date
        self.recordingID = recordingID
        self.event = event
    }
}

/// An append-only JSONL log, capped to its newest entries and excluded from backup.
public struct RecordingJournal: Sendable {
    public let fileURL: URL
    public let capacity: Int

    public init(directory: URL, capacity: Int = 2_000) {
        fileURL = directory.appending(path: "recording-log.jsonl", directoryHint: .notDirectory)
        self.capacity = capacity
    }

    public func append(_ event: JournalEvent, recordingID: UUID?, at date: Date = Date()) throws {
        var lines = try rawLines()
        lines.append(try String(decoding: JSONEncoder.capture.encode(JournalEntry(date: date, recordingID: recordingID, event: event)), as: UTF8.self))
        let kept = lines.suffix(capacity)
        try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data((kept.joined(separator: "\n") + "\n").utf8).write(to: fileURL, options: .atomic)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        var url = fileURL
        try url.setResourceValues(values)
    }

    /// Newest first.
    public func entries() throws -> [JournalEntry] {
        try rawLines().reversed().map { try JSONDecoder.capture.decode(JournalEntry.self, from: Data($0.utf8)) }
    }

    private func rawLines() throws -> [String] {
        guard FileManager.default.fileExists(atPath: fileURL.path) else { return [] }
        return try String(contentsOf: fileURL, encoding: .utf8).split(separator: "\n").map(String.init)
    }
}
