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

    public func take(requestID: UUID) -> DictationResult? {
        let file = file(for: requestID)
        guard let result = file.read() else { return nil }
        file.clear()
        return result
    }

    private func file(for requestID: UUID) -> SharedFile<DictationResult> {
        SharedFile(url: directory.appending(path: "\(requestID.uuidString).json", directoryHint: .notDirectory))
    }
}
