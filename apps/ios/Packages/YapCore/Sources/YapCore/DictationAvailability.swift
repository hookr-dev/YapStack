import Foundation

/// Whether the keyboard can dictate in place, read from the session file. The keyboard shows it
/// at rest: cold means the first tap opens YapStack; ready means a session holds the microphone.
public enum DictationAvailability: Equatable, Sendable {
    case cold
    /// `until` is when the session releases the microphone; nil means it has no countdown.
    case ready(until: Date?)

    /// A ready session whose deadline has passed is already over, even if the app hasn't
    /// rewritten the file yet. A session in use (starting, dictating, paused, finishing) is ready with no
    /// countdown: it restarts its countdown when the dictation ends.
    public init(_ session: DictationSessionState?, now: Date = Date()) {
        switch session {
        case nil:
            self = .cold
        case let .ready(until?) where until <= now:
            self = .cold
        case let .ready(until):
            self = .ready(until: until)
        case .starting, .dictating, .paused, .finishing:
            self = .ready(until: nil)
        }
    }

    public var isReady: Bool {
        if case .ready = self { true } else { false }
    }
}

/// A countdown shown in whole minutes, rounded up, so "1 min" stays until the session ends.
/// It changes only on minute boundaries, which is all a view needs to redraw.
public enum MinuteCountdown {
    public static func minutesLeft(until: Date, now: Date) -> Int {
        max(0, Int((until.timeIntervalSince(now) / 60).rounded(.up)))
    }

    /// "9 min", "1 hr", "1 hr 5 min".
    /// "9 min", "1 hr", "1 hr 5 min", or "less than a minute" once the deadline has passed, so it
    /// never reads "0 sec".
    public static func text(until: Date, now: Date) -> String {
        let minutes = minutesLeft(until: until, now: now)
        return minutes == 0 ? "less than a minute" : TimeInterval(minutes * 60).lengthText
    }

    /// The instants the text changes after `now`, up to and including `until`: one per minute,
    /// aligned to the deadline.
    public static func changes(until: Date, now: Date) -> [Date] {
        let minutes = minutesLeft(until: until, now: now)
        guard minutes > 0 else { return [] }
        return (0..<minutes).reversed().map { until.addingTimeInterval(-Double($0) * 60) }
    }

    /// A timeline's entries: `now`, so the first frame shows the current count, then each change.
    /// A timeline built from these redraws at most once a minute.
    public static func timeline(until: Date, now: Date) -> [Date] {
        [now] + changes(until: until, now: now)
    }
}
