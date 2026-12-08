import CryptoKit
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
    /// no typing, cursor moves, picked suggestions or document changes since, and the field
    /// isn't private now.
    public func allowsInsert(into document: some DictationDocument, edits: Int, fieldNowPrivate: Bool) -> Bool {
        !fieldNowPrivate && self == DocumentSnapshot(document, edits: edits)
    }

    /// False once the user is in another field: the rewrite is held at once.
    public func isSameField(as document: some DictationDocument) -> Bool {
        identifier == document.identifier
    }
}

/// The text around the cursor, kept as a digest so the App Group never holds what the user typed.
/// It is the only sign of the field that survives the keyboard going away and coming back: iOS
/// gives each appearance a new `documentIdentifier`, even when the screen only locked.
public struct DocumentFingerprint: Codable, Equatable, Sendable {
    public let digest: String

    public init(_ document: some DictationDocument) {
        let text = (document.contextBefore ?? "") + "\u{0}" + (document.contextAfter ?? "")
        digest = SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}
