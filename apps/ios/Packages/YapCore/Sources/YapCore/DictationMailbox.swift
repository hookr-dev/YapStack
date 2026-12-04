import Foundation

/// One-shot file drop for dictation results: the app posts, the keyboard takes.
public struct DictationMailbox: Sendable {
    public let directory: URL

    public init(directory: URL) {
        self.directory = directory
    }

    public func post(_ result: DictationResult) throws {
        try file(for: result.requestID).write(result)
    }

    public func take(requestID: UUID) throws -> DictationResult? {
        let file = file(for: requestID)
        guard FileManager.default.fileExists(atPath: file.url.path) else { return nil }
        let result = try JSONDecoder.shared.decode(DictationResult.self, from: Data(contentsOf: file.url))
        try FileManager.default.removeItem(at: file.url)
        return result
    }

    private func file(for requestID: UUID) -> SharedFile<DictationResult> {
        SharedFile(url: directory.appending(path: "\(requestID.uuidString).json", directoryHint: .notDirectory))
    }
}
