import Foundation

/// How long the warm dictation session holds the microphone after it is armed or last dictated.
/// The user picks it in Settings; the app stores the raw value.
public enum DictationSessionLength: String, CaseIterable, Codable, Sendable {
    case fiveMinutes
    case fifteenMinutes
    case oneHour
    /// No countdown: the session lasts until the user ends it, or until `openEndedCeiling`.
    case untilEnded

    public static let `default` = DictationSessionLength.fifteenMinutes
    public static let storageKey = "dictationSessionLength"

    /// iOS ends a Live Activity after eight hours, and the microphone is never held without one,
    /// so an open-ended session ends there too.
    public static let openEndedCeiling: TimeInterval = 8 * 3_600

    /// A missing or unknown stored value reads as the default.
    public init(storedValue: String?) {
        self = storedValue.flatMap(Self.init(rawValue:)) ?? .default
    }

    /// The countdown the session shows, or nil when it has none.
    public var duration: TimeInterval? {
        switch self {
        case .fiveMinutes: 5 * 60
        case .fifteenMinutes: 15 * 60
        case .oneHour: 3_600
        case .untilEnded: nil
        }
    }

    /// When the session releases the microphone, whether or not it shows a countdown.
    public var timeout: TimeInterval {
        duration ?? Self.openEndedCeiling
    }

    /// The deadline a session armed at `now` publishes; nil means "until you end it".
    public func deadline(from now: Date) -> Date? {
        duration.map { now.addingTimeInterval($0) }
    }

    public var title: String {
        switch self {
        case .fiveMinutes: "5 minutes"
        case .fifteenMinutes: "15 minutes"
        case .oneHour: "1 hour"
        case .untilEnded: "Until I end it"
        }
    }
}
