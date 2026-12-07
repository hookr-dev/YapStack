import Foundation

public enum RecordingKind: String, Codable, Sendable, CaseIterable {
    case meeting
    case voiceNote

    public var title: String {
        switch self {
        case .meeting: "Meeting"
        case .voiceNote: "Voice note"
        }
    }

    public var pluralTitle: String {
        switch self {
        case .meeting: "Meetings"
        case .voiceNote: "Voice notes"
        }
    }
}

/// Why a recording has no transcript. Every case keeps the audio and offers a retry.
public enum TranscriptionFailure: String, Codable, Sendable, Error, CaseIterable {
    case speechModelMissing
    case speechModelUnusable
    case noSpeech
    case recognitionFailed
    case appClosed

    public var reason: String {
        switch self {
        case .speechModelMissing: "Speech recognition isn't downloaded yet"
        case .speechModelUnusable: "Speech recognition couldn't start on this iPhone"
        case .noSpeech: "No speech recognized"
        case .recognitionFailed: "Transcription stopped with an error"
        case .appClosed: "YapStack closed before the transcript was done"
        }
    }
}

/// A transcription engine. A failure keeps the audio and says why; nothing falls back to
/// another recognizer.
public protocol Transcriber: Sendable {
    func transcribe(audioAt url: URL) async throws(TranscriptionFailure) -> String
}

/// Where a recording is in its life. The audio file exists in every state.
public enum RecordingState: Codable, Sendable, Equatable {
    /// Written before the first sample. Finding it at launch means the app exited mid-recording.
    case capturing
    /// Stopped and saved, waiting for or in transcription.
    case transcribing
    case interrupted
    case transcriptionFailed(TranscriptionFailure)
    case transcribed(text: String)

    /// The one status table every screen reads, so Home, the list and the detail never disagree.
    public var statusLine: String {
        switch self {
        case .capturing: "Recording"
        case .transcribing: "Transcribing on this iPhone"
        case .interrupted: "Recovered after YapStack closed. Audio saved."
        case .transcriptionFailed(let failure): "\(failure.reason). Audio saved."
        case .transcribed: "Transcribed"
        }
    }

    public var needsTranscript: Bool {
        switch self {
        case .interrupted, .transcriptionFailed: true
        case .capturing, .transcribing, .transcribed: false
        }
    }
}

public struct Recording: Codable, Sendable, Identifiable, Equatable {
    public let id: UUID
    public let kind: RecordingKind
    public let startedAt: Date
    public var duration: TimeInterval
    public var state: RecordingState

    public init(id: UUID = UUID(), kind: RecordingKind, startedAt: Date, duration: TimeInterval = 0, state: RecordingState = .capturing) {
        self.id = id
        self.kind = kind
        self.startedAt = startedAt
        self.duration = duration
        self.state = state
    }

    public var audioFileName: String { "\(id.uuidString).caf" }
}
