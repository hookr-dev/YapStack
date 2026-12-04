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

public enum TranscriptionFailure: String, Codable, Sendable, Error {
    case engineNotInstalled
}

/// A transcription engine. The app has none until the on-device speech model passes its
/// spike (G0.1); recordings then keep their audio and say so instead of using another recognizer.
public protocol Transcriber: Sendable {
    func transcribe(audioAt url: URL) async throws(TranscriptionFailure) -> String
}

/// Where a recording is in its life. The audio file exists in every state.
public enum RecordingState: Codable, Sendable, Equatable {
    /// Written before the first sample. Finding it at launch means the app exited mid-recording.
    case capturing
    case interrupted
    case transcriptionFailed(TranscriptionFailure)
    case transcribed(text: String)

    /// The one status table every screen reads, so Home, the list and the detail never disagree.
    public var statusLine: String {
        switch self {
        case .capturing: "Recording"
        case .interrupted: "Recording stopped unexpectedly. Audio saved"
        case .transcriptionFailed(.engineNotInstalled): "Audio saved. Speech recognition isn't on this iPhone yet"
        case .transcribed: "Transcribed"
        }
    }

    public var needsTranscript: Bool {
        switch self {
        case .interrupted, .transcriptionFailed: true
        case .capturing, .transcribed: false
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
