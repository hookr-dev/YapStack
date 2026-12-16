import Foundation

/// One-shot file drop for dictation results: the app posts, the keyboard takes.
///
/// A result holds dictated text, perhaps from a password field, so it is kept out of backups and
/// unreadable while the iPhone is locked. Unlike the outbox it must also be writable then: the app
/// posts after a slow transcription or a call ends a dictation, both of which can happen locked.
/// A result nobody takes, because the request was discarded, timed out or replaced, is swept once
/// it is `unclaimedLifetime` old, whenever a result is posted or taken or the exchange is opened.
public struct DictationMailbox: Sendable {
    /// How long a result for a request the keyboard is no longer waiting on stays.
    public static let unclaimedLifetime: TimeInterval = 5 * 60
    /// How long the result the keyboard is still waiting on stays, for a keyboard that comes back
    /// late to a handed-off dictation.
    public static let claimedLifetime: TimeInterval = 60 * 60

    public let directory: URL

    public init(directory: URL) {
        self.directory = directory
    }

    public func post(_ result: DictationResult) throws {
        sweep(keeping: result.requestID)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        var folder = directory
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? folder.setResourceValues(values)
        #if os(iOS)
        // A new file of this class can be created while locked, and can't be read once closed.
        let options: Data.WritingOptions = [.atomic, .completeFileProtectionUnlessOpen]
        #else
        let options: Data.WritingOptions = .atomic
        #endif
        try JSONEncoder.shared.encode(result).write(to: url(for: result.requestID), options: options)
    }

    public func take(requestID: UUID) -> DictationResult? {
        sweep(keeping: requestID)
        let file = SharedFile<DictationResult>(url: url(for: requestID))
        guard let result = file.read() else { return nil }
        file.clear()
        return result
    }

    /// Deletes every result older than `unclaimedLifetime`, except the one for `keeping`, which
    /// goes once it is older than `claimedLifetime`. Ages come from the files' modification dates,
    /// which stay readable while the iPhone is locked.
    public func sweep(keeping requestID: UUID?, now: Date = Date()) {
        let kept = requestID.map(url(for:))?.lastPathComponent
        let files = (try? FileManager.default.contentsOfDirectory(
            at: directory, includingPropertiesForKeys: [.contentModificationDateKey]
        )) ?? []
        for file in files where file.pathExtension == "json" {
            guard let modified = try? file.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate
            else { continue }
            let lifetime = file.lastPathComponent == kept ? Self.claimedLifetime : Self.unclaimedLifetime
            if now.timeIntervalSince(modified) > lifetime {
                try? FileManager.default.removeItem(at: file)
            }
        }
    }

    private func url(for requestID: UUID) -> URL {
        directory.appending(path: "\(requestID.uuidString).json", directoryHint: .notDirectory)
    }
}
