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

/// Where a recording was captured.
public enum RecordingOrigin: String, Codable, Sendable {
    case app
    /// Recorded by the keyboard, which didn't finish with it, and picked up by the app.
    case keyboard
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
    public var isPinned: Bool
    public let origin: RecordingOrigin

    public init(
        id: UUID = UUID(), kind: RecordingKind, startedAt: Date, duration: TimeInterval = 0, state: RecordingState = .capturing,
        isPinned: Bool = false, origin: RecordingOrigin = .app
    ) {
        self.id = id
        self.kind = kind
        self.startedAt = startedAt
        self.duration = duration
        self.state = state
        self.isPinned = isPinned
        self.origin = origin
    }

    private enum CodingKeys: String, CodingKey {
        case id, kind, startedAt, duration, state, isPinned, origin
    }

    /// Indexes written before pinning existed have no `isPinned`; those recordings are unpinned.
    /// Indexes written before keyboard recordings have no `origin`; those came from the app.
    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        id = try container.decode(UUID.self, forKey: .id)
        kind = try container.decode(RecordingKind.self, forKey: .kind)
        startedAt = try container.decode(Date.self, forKey: .startedAt)
        duration = try container.decode(TimeInterval.self, forKey: .duration)
        state = try container.decode(RecordingState.self, forKey: .state)
        isPinned = try container.decodeIfPresent(Bool.self, forKey: .isPinned) ?? false
        origin = try container.decodeIfPresent(RecordingOrigin.self, forKey: .origin) ?? .app
    }

    public var audioFileName: String { "\(id.uuidString).caf" }
}

extension Recording {
    /// Voice notes are titled by their first words; everything else by kind and time.
    public var title: String {
        if kind == .voiceNote, case .transcribed(let text) = state {
            let words = text.split(whereSeparator: \.isWhitespace).prefix(12)
            if !words.isEmpty { return words.joined(separator: " ").trimmingCharacters(in: .punctuationCharacters) }
        }
        let name = origin == .keyboard ? "Keyboard recording" : kind.title
        return "\(name), \(startedAt.formatted(date: .omitted, time: .shortened))"
    }
}
