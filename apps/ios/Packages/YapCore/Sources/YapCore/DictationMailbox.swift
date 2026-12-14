import Foundation

/// One-shot file drop for dictation results: the app posts, the keyboard takes.
public struct DictationMailbox: Sendable {
    public let directory: URL

    public init(directory: URL) {
        self.directory = directory
    }

    public init?(fileManager: FileManager = .default) {
        guard let container = AppGroup.containerURL(fileManager: fileManager) else { return nil }
        self.init(directory: container.appending(path: "Dictation/Results", directoryHint: .isDirectory))
    }

    public func post(_ result: DictationResult) throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let data = try JSONEncoder.mailbox.encode(result)
        try data.write(to: fileURL(for: result.requestID), options: .atomic)
    }

    public func take(requestID: UUID) throws -> DictationResult? {
        let url = fileURL(for: requestID)
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        let result = try JSONDecoder.mailbox.decode(DictationResult.self, from: Data(contentsOf: url))
        try FileManager.default.removeItem(at: url)
        return result
    }

    private func fileURL(for requestID: UUID) -> URL {
        directory.appending(path: "\(requestID.uuidString).json", directoryHint: .notDirectory)
    }
}

private extension JSONEncoder {
    static var mailbox: JSONEncoder {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        return encoder
    }
}

private extension JSONDecoder {
    static var mailbox: JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }
}
