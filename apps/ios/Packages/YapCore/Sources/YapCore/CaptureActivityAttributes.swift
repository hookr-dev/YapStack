#if os(iOS)
import ActivityKit
import Foundation

/// The Live Activity the app runs whenever it holds the microphone: a meeting, a voice note, or
/// the warm dictation session. Never carries transcript text; the Lock Screen is public.
public struct CaptureActivityAttributes: ActivityAttributes {
    public enum Kind: String, Codable, Hashable, Sendable {
        case meeting
        case voiceNote
        case dictation
    }

    public enum TranscriptStatus: String, Codable, Hashable, Sendable {
        case transcribing
        case ready
        case failed
    }

    public enum Phase: Codable, Hashable, Sendable {
        /// The dictation session holds the microphone and keeps nothing, until `until`, or until
        /// the user ends it when nil.
        case ready(until: Date?)
        /// Recording. `since` is shifted forward by pauses, so a timer from it shows the elapsed time.
        case live(since: Date)
        case paused(elapsed: TimeInterval)
        case saved(duration: TimeInterval, transcript: TranscriptStatus)
    }

    public struct ContentState: Codable, Hashable, Sendable {
        public var phase: Phase
        /// `CoarseLevels` bars, oldest first.
        public var bars: [UInt8]

        public init(phase: Phase, bars: [UInt8] = []) {
            self.phase = phase
            self.bars = bars
        }
    }

    public let kind: Kind
    public let startedAt: Date

    public init(kind: Kind, startedAt: Date) {
        self.kind = kind
        self.startedAt = startedAt
    }
}
#endif
