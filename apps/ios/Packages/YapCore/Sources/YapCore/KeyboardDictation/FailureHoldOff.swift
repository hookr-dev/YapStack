import Foundation

/// Stops retrying something that keeps failing: `threshold` failures within `window` hold it off
/// for `holdOff` from the last of them. A success forgets the failures.
public struct FailureHoldOff: Codable, Equatable, Sendable {
    public var threshold: Int
    public var window: TimeInterval
    public var holdOff: TimeInterval
    public private(set) var failures: [Date] = []

    public init(threshold: Int = 2, window: TimeInterval = 3_600, holdOff: TimeInterval = 3_600) {
        self.threshold = threshold
        self.window = window
        self.holdOff = holdOff
    }

    public mutating func recordFailure(at now: Date = Date()) {
        // Keeps what can still matter: failures inside the window, or the one that starts a hold.
        failures = (failures + [now]).filter { now.timeIntervalSince($0) < max(window, holdOff) }.suffix(threshold)
    }

    public mutating func recordSuccess() {
        failures = []
    }

    public func heldUntil(now: Date = Date()) -> Date? {
        guard failures.count >= threshold, let last = failures.last else { return nil }
        let first = failures[failures.count - threshold]
        guard last.timeIntervalSince(first) < window else { return nil }
        let until = last.addingTimeInterval(holdOff)
        return until > now ? until : nil
    }

    public func isHeldOff(now: Date = Date()) -> Bool {
        heldUntil(now: now) != nil
    }
}

extension FailureHoldOff {
    /// Reads the hold-off stored under `key`, or a fresh one.
    public static func load(from defaults: UserDefaults, key: String) -> FailureHoldOff {
        defaults.data(forKey: key).flatMap { try? JSONDecoder.shared.decode(FailureHoldOff.self, from: $0) } ?? FailureHoldOff()
    }

    public func save(to defaults: UserDefaults, key: String) {
        guard let data = try? JSONEncoder.shared.encode(self) else { return }
        defaults.set(data, forKey: key)
    }
}
