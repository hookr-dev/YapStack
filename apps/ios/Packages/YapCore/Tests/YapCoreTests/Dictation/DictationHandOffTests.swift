import Foundation
import Testing
@testable import YapCore

/// A result that finished while the keyboard was away, as when the screen locked mid-dictation.
struct DictationHandOffTests {
    struct Field: DictationDocument {
        var identifier: UUID? = UUID()
        var contextBefore: String?
        var contextAfter: String?
    }

    let exchange = DictationExchange(
        directory: FileManager.default.temporaryDirectory.appending(path: "handoff-\(UUID().uuidString)")
    )

    @Test func aFieldKeepsItsFingerprintAcrossAppearances() {
        let before = Field(contextBefore: "Sure, ", contextAfter: "")
        let afterUnlock = Field(identifier: UUID(), contextBefore: "Sure, ", contextAfter: "")
        #expect(DocumentFingerprint(before) == DocumentFingerprint(afterUnlock))
        #expect(DocumentFingerprint(Field(contextBefore: nil, contextAfter: nil)) == DocumentFingerprint(Field(contextBefore: "", contextAfter: "")))
    }

    @Test func theFingerprintChangesWithTheTextAroundTheCursor() {
        let field = DocumentFingerprint(Field(contextBefore: "Sure, ", contextAfter: ""))
        #expect(field != DocumentFingerprint(Field(contextBefore: "Sure, t", contextAfter: "")))
        #expect(field != DocumentFingerprint(Field(contextBefore: "Sure,", contextAfter: " ")))
        #expect(!field.digest.contains("Sure"))
    }

    @Test func aResultGoesInOnlyWhereItsDictationStarted() {
        let request = UUID()
        let field = DocumentFingerprint(Field(contextBefore: "Sure, ", contextAfter: ""))
        let origin = DictationOrigin(requestID: request, startedInPrivateField: false, document: field)
        #expect(DictationOrigin.insertsInPlace(request, stored: origin, document: field))
        let elsewhere = DocumentFingerprint(Field(contextBefore: "Dear team,", contextAfter: ""))
        #expect(!DictationOrigin.insertsInPlace(request, stored: origin, document: elsewhere))
        #expect(!DictationOrigin.insertsInPlace(UUID(), stored: origin, document: field))
        #expect(!DictationOrigin.insertsInPlace(request, stored: nil, document: field))
        let unfingerprinted = DictationOrigin(requestID: request, startedInPrivateField: false)
        #expect(!DictationOrigin.insertsInPlace(request, stored: unfingerprinted, document: field))
    }

    @Test func anOriginWrittenBeforeFingerprintsStillReads() throws {
        let request = UUID()
        let json = #"{"requestID":"\#(request.uuidString)","startedInPrivateField":false}"#
        let origin = try JSONDecoder().decode(DictationOrigin.self, from: Data(json.utf8))
        #expect(origin == DictationOrigin(requestID: request, startedInPrivateField: false))
    }

    @Test func aHandedOffResultIsTakenExactlyOnce() throws {
        let field = DocumentFingerprint(Field(contextBefore: "Sure, ", contextAfter: ""))
        let origin = DictationOrigin(requestID: UUID(), startedInPrivateField: false, document: field)
        try exchange.handOff(.transcribed("see you at six"), from: origin)

        let pending = try #require(exchange.pendingRequest.read())
        #expect(pending == origin.requestID)
        #expect(exchange.origin.read() == origin)
        #expect(DictationOrigin.insertsInPlace(pending, stored: exchange.origin.read(), document: field))
        #expect(exchange.mailbox.take(requestID: pending)?.outcome == .transcribed("see you at six"))
        #expect(exchange.mailbox.take(requestID: pending) == nil)
    }
}
