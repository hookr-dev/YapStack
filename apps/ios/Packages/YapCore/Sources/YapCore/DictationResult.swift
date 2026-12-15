import Foundation

public struct DictationResult: Codable, Equatable, Sendable {
    public enum Outcome: Codable, Equatable, Sendable {
        case transcribed(String)
        case failed(DictationFailure)
    }

    public let requestID: UUID
    public let outcome: Outcome
    public let createdAt: Date

    public init(requestID: UUID, outcome: Outcome, createdAt: Date = Date()) {
        self.requestID = requestID
        self.outcome = outcome
        self.createdAt = createdAt
    }
}

/// Why the app couldn't turn a dictation into text. The keyboard shows each one; it never
/// substitutes another recognizer.
public enum DictationFailure: Codable, Equatable, Sendable {
    case transcription(TranscriptionFailure, audio: DictationAudio)
    /// A meeting or voice note holds the microphone.
    case captureInProgress
    case microphoneUnavailable
    /// The microphone stopped mid-dictation, as for a call or new headphones, so the audio is incomplete.
    case interrupted(audio: DictationAudio)

    /// What became of the recorded audio. Nil for a dictation that never recorded.
    public var audio: DictationAudio? {
        switch self {
        case let .transcription(_, audio), let .interrupted(audio): audio
        case .captureInProgress, .microphoneUnavailable: nil
        }
    }
}

/// What became of a failed dictation's audio.
public enum DictationAudio: String, Codable, Sendable, CaseIterable {
    /// Silence, too short to transcribe, or from a private field, which leaves no record.
    case nothingToSave
    /// Sealed in `SealedAudioInbox.keyboardCaptures` for the library.
    case saved
    case notSaved
}
