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

    static let compose = InputTraits(keyboardType: 0, returnKeyType: 0, autocapitalizationType: 2, textContentType: nil, isSecureTextEntry: false)
    static let search = InputTraits(keyboardType: 10, returnKeyType: 6, autocapitalizationType: 0, textContentType: nil, isSecureTextEntry: false)

    func fingerprint(_ before: String?, _ after: String?, traits: InputTraits = compose) -> DocumentFingerprint {
        DocumentFingerprint(Field(contextBefore: before, contextAfter: after), traits: traits)
    }

    let exchange = DictationExchange(
        directory: FileManager.default.temporaryDirectory.appending(path: "handoff-\(UUID().uuidString)")
    )

    @Test func aFieldKeepsItsFingerprintAcrossAppearances() {
        let before = Field(contextBefore: "Sure, ", contextAfter: "")
        let afterUnlock = Field(identifier: UUID(), contextBefore: "Sure, ", contextAfter: "")
        #expect(DocumentFingerprint(before, traits: Self.compose) == DocumentFingerprint(afterUnlock, traits: Self.compose))
        #expect(fingerprint(nil, nil) == fingerprint("", ""))
    }

    @Test func twoEmptyFieldsWithDifferentTraitsDoNotMatch() {
        #expect(fingerprint("", "", traits: Self.compose) != fingerprint("", "", traits: Self.search))
        #expect(fingerprint("", "", traits: Self.search) == fingerprint("", "", traits: Self.search))
        var secure = Self.compose
        secure.isSecureTextEntry = true
        #expect(fingerprint("", "", traits: secure) != fingerprint("", ""))
    }

    @Test func theFingerprintChangesWithTheTextAroundTheCursor() {
        let field = fingerprint("Sure, ", "")
        #expect(field != fingerprint("Sure, t", ""))
        #expect(field != fingerprint("Sure,", " "))
        #expect(!field.digest.contains("Sure"))
    }

    @Test func aResultGoesInOnlyWhereItsDictationStarted() {
        let request = UUID()
        let field = fingerprint("Sure, ", "")
        let origin = DictationOrigin(requestID: request, startedInPrivateField: false, document: field)
        #expect(DictationOrigin.insertsInPlace(request, stored: origin, document: field))
        let elsewhere = fingerprint("Dear team,", "")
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
        let field = fingerprint("Sure, ", "")
        let origin = DictationOrigin(requestID: UUID(), startedInPrivateField: false, document: field)
        try exchange.handOff(.transcribed("see you at six", duration: 2.5), from: origin)

        let pending = try #require(exchange.pendingRequest.read())
        #expect(pending == origin.requestID)
        #expect(exchange.origin.read() == origin)
        #expect(DictationOrigin.insertsInPlace(pending, stored: exchange.origin.read(), document: field))
        #expect(exchange.mailbox.take(requestID: pending)?.outcome == .transcribed("see you at six", duration: 2.5))
        #expect(exchange.mailbox.take(requestID: pending) == nil)
    }
}
