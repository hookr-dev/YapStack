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
    case transcription(TranscriptionFailure)
    /// A meeting or voice note holds the microphone.
    case captureInProgress
    case microphoneUnavailable
    /// iOS took the microphone mid-dictation, as for a call, so what was kept is incomplete.
    case interrupted
}
