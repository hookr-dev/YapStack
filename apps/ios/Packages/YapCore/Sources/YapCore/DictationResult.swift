import Foundation

public struct DictationResult: Codable, Equatable, Sendable {
    public enum Outcome: Codable, Equatable, Sendable {
        /// The words, and how long the captured audio was. Nil in a file written before the
        /// length was kept.
        case transcribed(String, duration: TimeInterval? = nil)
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

/// A result the app couldn't leave in the mailbox, and what became of its audio. The app writes it
/// before going back to ready, so the keyboard waiting on that request can say whether anything
/// was kept. No record, or one for another request, means the keyboard doesn't know.
public struct UndeliveredResult: Codable, Equatable, Sendable {
    public let requestID: UUID
    public let audio: DictationAudio

    public init(requestID: UUID, audio: DictationAudio) {
        self.requestID = requestID
        self.audio = audio
    }

    /// True only when `record` is for `requestID` and says its audio was saved.
    public static func savedAudio(of requestID: UUID, in record: UndeliveredResult?) -> Bool {
        record?.requestID == requestID && record?.audio == .saved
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
