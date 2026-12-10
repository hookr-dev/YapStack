import Foundation

/// Whether the keyboard holds other apps' audio (music, podcasts) for a dictation. The keyboard
/// interrupts that audio from its own process, because it runs in the foreground host app while
/// YapStack records in the background, where iOS refuses a session that doesn't mix. Releasing
/// with `notifyOthersOnDeactivation` lets the other app resume.
///
/// Pure bookkeeping, keyed by the dictation that took the hold: a late release or activation
/// failure from an earlier dictation can't drop a later one's hold, and nothing is released that
/// wasn't taken.
public struct OtherAudioHold: Equatable, Sendable {
    /// How other audio is held.
    public enum Style: Equatable, Sendable {
        /// A session that doesn't mix: other audio pauses until the release.
        case pause
        /// A mixing session that ducks music and pauses spoken audio, for when a pause would also
        /// interrupt YapStack's own recorder.
        case duck
    }

    /// The dictation holding other audio, if any.
    public private(set) var owner: UUID?

    public init() {}

    /// True when the caller should activate now. `interruptibleAudioPlaying` is audio a session
    /// that doesn't mix would pause; with none there is nothing to pause or resume later.
    public mutating func begin(_ dictation: UUID, interruptibleAudioPlaying: Bool) -> Bool {
        guard owner == nil, interruptibleAudioPlaying else { return false }
        owner = dictation
        return true
    }

    /// The activation failed, so `dictation` has nothing to release.
    public mutating func activationFailed(_ dictation: UUID) {
        if owner == dictation { owner = nil }
    }

    /// True when the caller should deactivate with `notifyOthersOnDeactivation` now.
    public mutating func end(_ dictation: UUID) -> Bool {
        guard owner == dictation else { return false }
        owner = nil
        return true
    }

    /// For endings that don't belong to one dictation: the keyboard hiding, an interruption, the
    /// watchdog. True when something was held.
    public mutating func endAny() -> Bool {
        defer { owner = nil }
        return owner != nil
    }
}
