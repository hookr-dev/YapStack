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

    public func end() {
        defaults.removeObject(forKey: key)
    }

    /// The mark another process left and never cleared, taken so it is counted once.
    public func takeStale() -> Mark? {
        guard let data = defaults.data(forKey: key),
              let mark = try? JSONDecoder.shared.decode(Mark.self, from: data),
              mark.processID != processID
        else { return nil }
        end()
        return mark
    }
}
