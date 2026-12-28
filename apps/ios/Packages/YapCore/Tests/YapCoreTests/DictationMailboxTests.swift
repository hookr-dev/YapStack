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

    @Test func aResultWrittenBeforeLengthsWereKeptStillReads() throws {
        let outcome = try JSONDecoder().decode(
            DictationResult.Outcome.self, from: Data(#"{"transcribed":{"_0":"Hi."}}"#.utf8)
        )
        #expect(outcome == .transcribed("Hi."))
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

    private func age(_ id: UUID, by seconds: TimeInterval) throws {
        let file = mailbox.directory.appending(path: "\(id.uuidString).json")
        try FileManager.default.setAttributes([.modificationDate: Date().addingTimeInterval(-seconds)], ofItemAtPath: file.path)
    }

    private func isPresent(_ id: UUID) -> Bool {
        FileManager.default.fileExists(atPath: mailbox.directory.appending(path: "\(id.uuidString).json").path)
    }

    @Test func sweepDeletesResultsNobodyTookOnceTheyAreOld() throws {
        let stale = UUID(), fresh = UUID()
        try mailbox.post(DictationResult(requestID: stale, outcome: .transcribed("hunter2")))
        try mailbox.post(DictationResult(requestID: fresh, outcome: .transcribed("just now")))
        try age(stale, by: DictationMailbox.unclaimedLifetime + 1)

        mailbox.sweep(keeping: nil)

        #expect(!isPresent(stale))
        #expect(isPresent(fresh))
    }

    @Test func sweepKeepsTheResultTheKeyboardIsWaitingOnUntilItsLongerLifetime() throws {
        let waiting = UUID()
        try mailbox.post(DictationResult(requestID: waiting, outcome: .transcribed("handed off")))
        try age(waiting, by: DictationMailbox.unclaimedLifetime + 1)
        mailbox.sweep(keeping: waiting)
        #expect(isPresent(waiting))

        try age(waiting, by: DictationMailbox.claimedLifetime + 1)
        mailbox.sweep(keeping: waiting)
        #expect(!isPresent(waiting))
    }

    @Test func postingAndTakingSweepOrphans() throws {
        let orphan = UUID()
        try mailbox.post(DictationResult(requestID: orphan, outcome: .transcribed("discarded")))
        try age(orphan, by: DictationMailbox.unclaimedLifetime + 1)
        _ = mailbox.take(requestID: UUID())
        #expect(!isPresent(orphan))

        let second = UUID()
        try mailbox.post(DictationResult(requestID: second, outcome: .transcribed("timed out")))
        try age(second, by: DictationMailbox.unclaimedLifetime + 1)
        let next = DictationResult(requestID: UUID(), outcome: .transcribed("next"))
        try mailbox.post(next)
        #expect(!isPresent(second))
        #expect(mailbox.take(requestID: next.requestID)?.outcome == .transcribed("next"))
    }

    @Test func postThrowsWhenTheResultCannotBeWritten() throws {
        // A file where the folder should be: the app has to hear about the failure.
        let blocked = FileManager.default.temporaryDirectory.appending(path: "mailbox-blocked-\(UUID().uuidString)")
        try Data().write(to: blocked)
        #expect(throws: (any Error).self) {
            try DictationMailbox(directory: blocked).post(DictationResult(requestID: UUID(), outcome: .transcribed("kept")))
        }
    }

    @Test func theExchangeSweepKeepsThePendingRequestsResult() throws {
        let exchange = DictationExchange(directory: mailbox.directory.deletingLastPathComponent().appending(path: "exchange-\(UUID().uuidString)"))
        let pending = UUID(), orphan = UUID()
        try exchange.pendingRequest.write(pending)
        try exchange.mailbox.post(DictationResult(requestID: pending, outcome: .transcribed("waiting")))
        try exchange.mailbox.post(DictationResult(requestID: orphan, outcome: .transcribed("left behind")))
        let later = Date().addingTimeInterval(DictationMailbox.unclaimedLifetime + 1)

        exchange.sweepResults(now: later)

        #expect(exchange.mailbox.take(requestID: orphan) == nil)
        #expect(exchange.mailbox.take(requestID: pending)?.outcome == .transcribed("waiting"))
    }
}
