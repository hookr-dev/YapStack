import Foundation

/// What the keyboard can read of the host document.
public protocol DictationDocument {
    var identifier: UUID? { get }
    var contextBefore: String? { get }
    var contextAfter: String? { get }
}

/// The host document when an AI rewrite starts, and the count of the user's own edits so far.
/// The rewrite inserts only if nothing moved while it ran; otherwise its text waits in the strip.
public struct DocumentSnapshot: Equatable, Sendable {
    public let identifier: UUID?
    public let contextBefore: String?
    public let contextAfter: String?
    public let edits: Int

    public init(_ document: some DictationDocument, edits: Int) {
        identifier = document.identifier
        contextBefore = document.contextBefore
        contextAfter = document.contextAfter
        self.edits = edits
    }

    /// True when the text can go in where the dictation was started: same field, same cursor,
    /// and no typing, cursor moves or picked suggestions since.
    public func allowsInsert(into document: some DictationDocument, edits: Int) -> Bool {
        self == DocumentSnapshot(document, edits: edits)
    }
}
