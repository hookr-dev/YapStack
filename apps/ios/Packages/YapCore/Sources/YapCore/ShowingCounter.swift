import Foundation

/// Counts how many times something has been shown, persisted in `UserDefaults`, so a hint can be
/// shown in full the first few times and compactly after that.
public struct ShowingCounter: @unchecked Sendable {
    public enum Detail: Equatable, Sendable {
        case full
        case compact
    }

    private let defaults: UserDefaults
    private let key: String
    /// How many showings are in full before the compact form takes over.
    public let fullShowings: Int

    public init(key: String, fullShowings: Int, defaults: UserDefaults = .standard) {
        self.key = key
        self.fullShowings = fullShowings
        self.defaults = defaults
    }

    public var count: Int {
        defaults.integer(forKey: key)
    }

    /// Records one showing and returns how much detail it gets.
    public func recordShowing() -> Detail {
        let previous = count
        defaults.set(previous + 1, forKey: key)
        return previous < fullShowings ? .full : .compact
    }
}
