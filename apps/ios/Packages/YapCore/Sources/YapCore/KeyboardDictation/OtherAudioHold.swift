/// Whether the keyboard holds other apps' audio (music, podcasts) for a dictation. The keyboard
/// interrupts that audio from its own process, because it runs in the foreground host app while
/// YapStack records in the background, where iOS refuses a session that doesn't mix. Releasing
/// with `notifyOthersOnDeactivation` lets the other app resume.
///
/// Pure bookkeeping: the caller activates when `begin` says so and deactivates when `end` says so,
/// so nothing is ever released that this hold didn't take, and nothing is taken twice.
public struct OtherAudioHold: Equatable, Sendable {
    /// How other audio is held.
    public enum Style: Equatable, Sendable {
        /// A session that doesn't mix: other audio pauses until the release.
        case pause
        /// A mixing session that ducks music and pauses spoken audio, for when a pause would also
        /// interrupt YapStack's own recorder.
        case duck
    }

    public private(set) var isHeld = false

    public init() {}

    /// True when the caller should activate now: other audio is playing and nothing is held yet.
    /// With nothing playing there is nothing to pause and nothing to resume later.
    public mutating func begin(otherAudioPlaying: Bool) -> Bool {
        guard !isHeld, otherAudioPlaying else { return false }
        isHeld = true
        return true
    }

    /// The activation failed, so there is nothing to release.
    public mutating func activationFailed() {
        isHeld = false
    }

    /// True when the caller should deactivate with `notifyOthersOnDeactivation` now.
    public mutating func end() -> Bool {
        defer { isHeld = false }
        return isHeld
    }
}
