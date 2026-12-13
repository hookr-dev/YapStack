import Foundation
import Testing
@testable import YapCore

struct DictationMailboxTests {
    let mailbox = DictationMailbox(
        directory: FileManager.default.temporaryDirectory.appending(path: "mailbox-\(UUID().uuidString)")
    )

    @Test func takeReturnsThePostedResultOnce() throws {
        let result = DictationResult(
            requestID: UUID(),
            outcome: .transcribed("So let's meet Tuesday."),
            createdAt: Date(timeIntervalSince1970: 1_800_000_000)
        )
        try mailbox.post(result)

        #expect(mailbox.take(requestID: result.requestID) == result)
        #expect(mailbox.take(requestID: result.requestID) == nil)
    }

    @Test func takeIgnoresOtherRequests() throws {
        try mailbox.post(DictationResult(requestID: UUID(), outcome: .transcribed("a")))
        #expect(mailbox.take(requestID: UUID()) == nil)
    }

    @Test func preservesTheFailure() throws {
        let result = DictationResult(requestID: UUID(), outcome: .failed(.transcription(.speechModelMissing, audio: .saved)))
        try mailbox.post(result)
        #expect(mailbox.take(requestID: result.requestID)?.outcome == .failed(.transcription(.speechModelMissing, audio: .saved)))
    }
}
