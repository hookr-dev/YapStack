import Foundation

/// What a chat over one session reads, cut to a budget by the library (`chat_context` in the
/// mobile FFI): the transcript in the desktop's chat lines, and the notes as Markdown.
public struct ChatSessionContext: Equatable, Sendable {
    public var title: String
    public var isPinned: Bool
    /// `[seg:ID m:ss] (Speaker) text` lines.
    public var transcript: String
    public var notes: String
    public var notesTruncated: Bool
    /// Segments left wholly out. A segment cut short partway counts as in, so this can be 0
    /// while `transcriptCutAt` says the transcript was cut.
    public var segmentsLeftOut: Int
    /// Seconds into the recording where the transcript stops, whenever any of it was left out.
    public var transcriptCutAt: Double?
    /// Segment id to its offset, for showing `[[seg:ID]]` citations as times.
    public var citations: [String: Double]

    public init(
        title: String,
        isPinned: Bool = false,
        transcript: String,
        notes: String,
        notesTruncated: Bool = false,
        segmentsLeftOut: Int = 0,
        transcriptCutAt: Double? = nil,
        citations: [String: Double] = [:]
    ) {
        self.title = title
        self.isPinned = isPinned
        self.transcript = transcript
        self.notes = notes
        self.notesTruncated = notesTruncated
        self.segmentsLeftOut = segmentsLeftOut
        self.transcriptCutAt = transcriptCutAt
        self.citations = citations
    }

    public var isCut: Bool { notesTruncated || transcriptCutAt != nil }
}

/// How many characters of transcript and notes a chat sends.
public enum ChatContextBudget {
    /// The desktop's chat sends the whole transcript and note; the budget it documents is about
    /// 100k tokens (docs/AI_CONTEXT.md), which is about 400,000 characters of English. A recording
    /// has to run for several hours to reach it.
    public static let desktop = 400_000
    /// Apple's on-device model reads 4,096 tokens, its answer included. This leaves room for the
    /// instructions, a little of the conversation, and the answer.
    public static let onDevice = 6_000

    public static func chars(for provider: AIProvider) -> Int {
        provider.kind.isOnDevice ? onDevice : desktop
    }
}
