import Foundation

/// A mark set when something starts and cleared when it ends, so a process that died part way
/// leaves it behind. It names the process that set it: a mark from this same process belongs to a
/// run that may still be finishing, so only another process's mark is stale.
public struct UnfinishedRunMarker {
    public struct Mark: Codable, Equatable, Sendable {
        public let processID: Int32
        public let startedAt: Date
    }

    private let defaults: UserDefaults
    private let key: String
    private let processID: Int32

    public init(defaults: UserDefaults, key: String, processID: Int32 = ProcessInfo.processInfo.processIdentifier) {
        self.defaults = defaults
        self.key = key
        self.processID = processID
    }

    /// Sets the mark for a run starting now.
    public func begin(at now: Date = Date()) {
        guard let data = try? JSONEncoder.shared.encode(Mark(processID: processID, startedAt: now)) else { return }
        defaults.set(data, forKey: key)
    }

    /// Clears this process's mark. Another process's mark is its own run's, still going or stale.
    public func end() {
        guard mark?.processID == processID else { return }
        defaults.removeObject(forKey: key)
    }

    private var mark: Mark? {
        defaults.data(forKey: key).flatMap { try? JSONDecoder.shared.decode(Mark.self, from: $0) }
    }

    /// The mark another process left and never cleared, taken so it is counted once.
    public func takeStale() -> Mark? {
        guard let mark, mark.processID != processID else { return nil }
        defaults.removeObject(forKey: key)
        return mark
    }
}
