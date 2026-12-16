import Foundation

/// Recordings on disk: one JSON index plus one audio file per recording, newest first. The index
/// holds recordings on their way to a transcript; a transcribed one moves to the library database
/// and its audio stays here, named by its id.
public struct RecordingStore: Sendable {
    public let directory: URL

    public init(directory: URL) {
        self.directory = directory
    }

    private var indexURL: URL { directory.appending(path: "recordings.json", directoryHint: .notDirectory) }

    public func audioURL(for recording: Recording) -> URL {
        directory.appending(path: recording.audioFileName, directoryHint: .notDirectory)
    }

    public func audioURL(id: UUID) -> URL {
        directory.appending(path: "\(id.uuidString).caf", directoryHint: .notDirectory)
    }

    public func load() throws -> [Recording] {
        guard FileManager.default.fileExists(atPath: indexURL.path) else { return [] }
        return try JSONDecoder.capture.decode([Recording].self, from: Data(contentsOf: indexURL))
    }

    @discardableResult
    public func upsert(_ recording: Recording) throws -> [Recording] {
        var recordings = try load()
        if let index = recordings.firstIndex(where: { $0.id == recording.id }) {
            recordings[index] = recording
        } else {
            recordings.insert(recording, at: 0)
        }
        try write(recordings)
        return recordings
    }

    @discardableResult
    public func delete(_ recording: Recording) throws -> [Recording] {
        let recordings = try load().filter { $0.id != recording.id }
        try write(recordings)
        let audio = audioURL(for: recording)
        if FileManager.default.fileExists(atPath: audio.path) {
            try FileManager.default.removeItem(at: audio)
        }
        return recordings
    }

    /// Drops the recording from the index and keeps its audio.
    @discardableResult
    public func removeEntry(_ id: Recording.ID) throws -> [Recording] {
        let recordings = try load()
        let remaining = recordings.filter { $0.id != id }
        if remaining.count != recordings.count { try write(remaining) }
        return remaining
    }

    /// Settles recordings a previous run left mid-flight and returns them: `capturing` becomes
    /// `interrupted`, and `transcribing` fails with `appClosed`. The caller may transcribe an
    /// `appClosed` one again once (`retriesAtLaunch`), so a crash in the engine can't loop.
    /// Run once at launch, before any new recording starts.
    public func recoverInterrupted() throws -> [Recording] {
        var recordings = try load()
        var recovered: [Recording] = []
        for index in recordings.indices {
            switch recordings[index].state {
            case .capturing: recordings[index].state = .interrupted
            case .transcribing: recordings[index].state = .transcriptionFailed(.appClosed)
            default: continue
            }
            recovered.append(recordings[index])
        }
        if !recovered.isEmpty { try write(recordings) }
        return recovered
    }

    private func write(_ recordings: [Recording]) throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try JSONEncoder.capture.encode(recordings).write(to: indexURL, options: .atomic)
    }
}

extension JSONEncoder {
    static var capture: JSONEncoder {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        return encoder
    }
}

extension JSONDecoder {
    static var capture: JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }
}
