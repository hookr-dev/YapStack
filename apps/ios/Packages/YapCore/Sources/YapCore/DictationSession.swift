import Foundation

/// The app's warm dictation session, as the keyboard reads it from the App Group. The app is
/// its only writer; no file means no session.
public enum DictationSessionState: Codable, Equatable, Sendable {
    /// The microphone is held and nothing is being kept, until the session times out at `until`.
    /// Nil means no countdown: the session lasts until the user ends it.
    case ready(until: Date?)
    /// The microphone had stopped and is restarting for this request. A running one skips this.
    case starting(requestID: UUID)
    /// `startedAt` is shifted forward by any pause, so elapsed time is `now - startedAt`.
    case dictating(requestID: UUID, startedAt: Date)
    case paused(requestID: UUID, elapsed: TimeInterval)
    case finishing(requestID: UUID)

    public var requestID: UUID? {
        switch self {
        case .ready: nil
        case let .starting(id), let .dictating(id, _), let .paused(id, _), let .finishing(id): id
        }
    }
}

/// A dictation the keyboard can insert again. Text only, kept for a day.
public struct RecentDictation: Codable, Equatable, Hashable, Sendable {
    public static let lifetime: TimeInterval = 24 * 3_600
    public static let limit = 10

    public let text: String
    public let createdAt: Date

    public init(text: String, createdAt: Date = Date()) {
        self.text = text
        self.createdAt = createdAt
    }

    /// Newest first, at most `limit`, none older than `lifetime`.
    public static func pruned(_ items: [RecentDictation], now: Date = Date()) -> [RecentDictation] {
        Array(items.filter { now.timeIntervalSince($0.createdAt) < lifetime }
            .sorted { $0.createdAt > $1.createdAt }
            .prefix(limit))
    }
}

/// Where the app and the keyboard exchange dictation state in the App Group. The keyboard writes
/// the pending request and adds its own dictations to Recents; the app writes everything else.
public struct DictationExchange: Sendable {
    public let session: SharedFile<DictationSessionState>
    public let pendingRequest: SharedFile<UUID>
    public let recent: SharedFile<[RecentDictation]>
    public let mailbox: DictationMailbox
    /// Written by the keyboard with each pending request.
    public let origin: SharedFile<DictationOrigin>
    /// Written by the app when a result couldn't be posted to `mailbox`.
    public let undelivered: SharedFile<UndeliveredResult>

    public init(directory: URL) {
        session = SharedFile(url: directory.appending(path: "session.json"))
        pendingRequest = SharedFile(url: directory.appending(path: "pending-request.json"))
        recent = SharedFile(url: directory.appending(path: "recent.json"))
        mailbox = DictationMailbox(directory: directory.appending(path: "Results", directoryHint: .isDirectory))
        origin = SharedFile(url: directory.appending(path: "pending-origin.json"))
        undelivered = SharedFile(url: directory.appending(path: "undelivered-result.json"))
    }

    /// Nil when the App Group is unreachable, as it is to a keyboard without Full Access. Opening
    /// the exchange sweeps results nobody took (`DictationMailbox.sweep`).
    public init?(fileManager: FileManager = .default) {
        guard let container = AppGroup.containerURL(fileManager: fileManager) else { return nil }
        self.init(directory: container.appending(path: "Dictation", directoryHint: .isDirectory))
        sweepResults()
    }

    /// Deletes results nobody took, keeping the one the keyboard is still waiting on.
    public func sweepResults(now: Date = Date()) {
        mailbox.sweep(keeping: pendingRequest.read(), now: now)
    }

    /// Leaves a result for the next keyboard that appears, as the app's session does: the keyboard
    /// that made it went away before it could insert it.
    public func handOff(_ outcome: DictationResult.Outcome, from origin: DictationOrigin) throws {
        try self.origin.write(origin)
        try pendingRequest.write(origin.requestID)
        try mailbox.post(DictationResult(requestID: origin.requestID, outcome: outcome))
    }

    public func remember(_ text: String, now: Date = Date()) throws {
        try recent.write(RecentDictation.pruned([RecentDictation(text: text, createdAt: now)] + (recent.read() ?? []), now: now))
    }

    /// Replaces the text of the Recents entry from `createdAt`, as when a held dictation is
    /// rewritten later. Nothing changes when there is no such entry. The files keep whole
    /// seconds, so times match to the second.
    @discardableResult
    public func replaceRecent(createdAt: Date, with text: String) throws -> Bool {
        guard var items = recent.read(), let index = items.firstIndex(where: { abs($0.createdAt.timeIntervalSince(createdAt)) < 1 }) else { return false }
        items[index] = RecentDictation(text: text, createdAt: createdAt)
        try recent.write(items)
        return true
    }

    /// Adds the dictation from `createdAt`, or replaces its text if Recents has it. The keyboard
    /// adds a dictation when it inserts it and the app again when it saves it, so it stays one entry.
    public func rememberOrReplace(_ text: String, createdAt: Date) throws {
        guard try !replaceRecent(createdAt: createdAt, with: text) else { return }
        try remember(text, now: createdAt)
    }
}
