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
            rawText: "um so lets meet tuesday",
            cleanedText: "So let's meet Tuesday.",
            cleanupFailure: nil,
            createdAt: Date(timeIntervalSince1970: 1_800_000_000)
        )
        try mailbox.post(result)

        #expect(try mailbox.take(requestID: result.requestID) == result)
        #expect(try mailbox.take(requestID: result.requestID) == nil)
    }

    @Test func takeIgnoresOtherRequests() throws {
        try mailbox.post(DictationResult(requestID: UUID(), rawText: "a", cleanedText: nil, cleanupFailure: nil))
        #expect(try mailbox.take(requestID: UUID()) == nil)
    }

    @Test func preservesCleanupFailure() throws {
        let result = DictationResult(
            requestID: UUID(),
            rawText: "hello",
            cleanedText: nil,
            cleanupFailure: "OpenRouter returned 401"
        )
        try mailbox.post(result)
        #expect(try mailbox.take(requestID: result.requestID)?.cleanupFailure == "OpenRouter returned 401")
    }
}
