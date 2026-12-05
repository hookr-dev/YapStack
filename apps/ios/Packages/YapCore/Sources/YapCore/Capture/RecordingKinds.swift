import Foundation

/// Whether each saved session recorded on this iPhone was a meeting or a voice note. The desktop's
/// schema has no such column, so this stays in a device-local file beside the audio, keyed by
/// session id. A session without an entry came from elsewhere and shows under All only.
public struct RecordingKinds: Sendable {
    public let directory: URL

    public init(directory: URL) {
        self.directory = directory
    }

    private var fileURL: URL { directory.appending(path: "recording-kinds.json", directoryHint: .notDirectory) }

    public func load() throws -> [String: RecordingKind] {
        guard FileManager.default.fileExists(atPath: fileURL.path) else { return [:] }
        return try JSONDecoder().decode([String: RecordingKind].self, from: Data(contentsOf: fileURL))
    }

    public func set(_ kind: RecordingKind, for sessionID: String) throws {
        var kinds = try load()
        guard kinds[sessionID] != kind else { return }
        kinds[sessionID] = kind
        try write(kinds)
    }

    public func remove(_ sessionID: String) throws {
        var kinds = try load()
        guard kinds.removeValue(forKey: sessionID) != nil else { return }
        try write(kinds)
    }

    private func write(_ kinds: [String: RecordingKind]) throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        try encoder.encode(kinds).write(to: fileURL, options: .atomic)
    }
}
