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

    /// What the caller does to let other audio resume.
    public enum Release: Equatable, Sendable {
        /// Deactivate with `notifyOthersOnDeactivation`.
        case deactivate
        /// The session was interrupted after it paused the other audio, so deactivating alone
        /// tells nobody anything: activate it again, then deactivate with the notice.
        case reactivateThenDeactivate
    }

    /// The dictation holding other audio, if any.
    public private(set) var owner: UUID?
    /// Something interrupted the hold's own session while it was kept, as WebKit's capture does
    /// in the keyboard.
    public private(set) var isInterrupted = false
    private var keepsThroughInterruption = false

    public init() {}

    /// True when the caller should activate now. `interruptibleAudioPlaying` is audio a session
    /// that doesn't mix would pause; with none there is nothing to pause or resume later.
    /// `keepsThroughInterruption` is for a hold that its own dictation's capture interrupts.
    public mutating func begin(_ dictation: UUID, interruptibleAudioPlaying: Bool, keepsThroughInterruption: Bool = false) -> Bool {
        guard owner == nil, interruptibleAudioPlaying else { return false }
        owner = dictation
        isInterrupted = false
        self.keepsThroughInterruption = keepsThroughInterruption
        return true
    }

    /// The activation failed, so `dictation` has nothing to release.
    public mutating func activationFailed(_ dictation: UUID) {
        if owner == dictation { clear() }
    }

    /// The hold's session was interrupted. True when the caller should release now; false when
    /// the hold is kept, marked interrupted, for its dictation's real ending.
    public mutating func interruptionBegan() -> Bool {
        guard owner != nil else { return false }
        guard keepsThroughInterruption else { return true }
        isInterrupted = true
        return false
    }

    /// How to release for `dictation`, or nil when it doesn't hold other audio.
    public mutating func end(_ dictation: UUID) -> Release? {
        guard owner == dictation else { return nil }
        return endAny()
    }

    /// For endings that don't belong to one dictation: the keyboard hiding, the watchdog.
    public mutating func endAny() -> Release? {
        guard owner != nil else { return nil }
        defer { clear() }
        return isInterrupted ? .reactivateThenDeactivate : .deactivate
    }

    private mutating func clear() {
        owner = nil
        isInterrupted = false
        keepsThroughInterruption = false
    }
}
