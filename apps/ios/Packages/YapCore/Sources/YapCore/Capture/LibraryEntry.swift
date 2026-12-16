import Foundation

/// One row of the library: a recording still on its way to a transcript, kept in the device-local
/// `RecordingStore`, or a session saved in the library database.
public struct LibraryEntry: Identifiable, Equatable, Sendable {
    public enum Status: Equatable, Sendable {
        case pending(Recording)
        case saved
    }

    /// The session id: a lowercase UUID, as the desktop writes them.
    public let id: String
    public var title: String
    public var startedAt: Date
    public var duration: TimeInterval?
    public var isPinned: Bool
    /// Typed on the desktop rather than recorded.
    public var isTypedNote: Bool
    /// Known for recordings made on this iPhone.
    public var kind: RecordingKind?
    public var status: Status

    public init(
        id: String, title: String, startedAt: Date, duration: TimeInterval?, isPinned: Bool, isTypedNote: Bool,
        kind: RecordingKind?, status: Status
    ) {
        self.id = id
        self.title = title
        self.startedAt = startedAt
        self.duration = duration
        self.isPinned = isPinned
        self.isTypedNote = isTypedNote
        self.kind = kind
        self.status = status
    }

    public init(pending recording: Recording) {
        self.init(
            id: recording.sessionID, title: recording.title, startedAt: recording.startedAt, duration: recording.duration,
            isPinned: recording.isPinned, isTypedNote: false, kind: recording.kind, status: .pending(recording)
        )
    }

    public var pendingRecording: Recording? {
        if case .pending(let recording) = status { recording } else { nil }
    }
}

extension Recording {
    /// The id this recording's session has in the library database.
    public var sessionID: String { id.uuidString.lowercased() }
}
