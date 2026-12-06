import Foundation
import Testing
@testable import YapCore

/// The keyboard's dictations reach the library once each, whatever happens between handing over
/// and deleting the file.
struct DictationOutboxTests {
    func outbox() -> DictationOutbox {
        DictationOutbox(directory: FileManager.default.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory))
    }

    func record(_ output: String, at seconds: TimeInterval) -> DictationRecord {
        DictationRecord(slotID: "3", slotName: "Engineer", raw: "um \(output)", output: output, aiPrompt: nil,
                        createdAt: Date(timeIntervalSince1970: seconds))
    }

    @Test func drainSavesEachRecordOnceOldestFirstAndEmptiesTheOutbox() throws {
        let outbox = outbox()
        try outbox.post(record("second", at: 20))
        try outbox.post(record("first", at: 10))
        var saved: [String] = []

        let added = outbox.drain { saved.append($0.output); return true }

        #expect(added == 2)
        #expect(saved == ["first", "second"])
        #expect(outbox.pending().isEmpty)
        #expect(outbox.drain { _ in Issue.record("nothing left to save"); return true } == 0)
    }

    @Test func aDrainCutShortBeforeTheDeleteNeverMakesASecondRow() throws {
        let outbox = outbox()
        let record = record("text", at: 10)
        try outbox.post(record)
        var rows: Set<UUID> = []
        let insert: (DictationRecord) -> Bool = { rows.insert($0.id).inserted }

        // The first run saved the row but died before deleting the file.
        _ = insert(record)
        let added = outbox.drain(into: insert)

        #expect(added == 0)
        #expect(rows == [record.id])
        #expect(outbox.pending().isEmpty)
    }

    @Test func aFailedInsertKeepsTheFileForTheNextDrain() throws {
        struct Locked: Error {}
        let outbox = outbox()
        try outbox.post(record("text", at: 10))

        #expect(throws: Locked.self) { try outbox.drain { _ in throw Locked() } }
        #expect(outbox.pending().count == 1)
    }

    @Test func theRecordKeepsTheInstructionsOnlyWhenTheAIRewrote() {
        let provider = AIProvider(id: "a", kind: .custom, label: "A", baseURL: "http://x")
        let rewritten = DictatedText(slotID: "3", slotName: "Engineer", raw: "um hi", polished: "Hi.",
                                     ai: .rewritten("Hello.", provider: provider, model: "m"))
        let failed = DictatedText(slotID: "3", slotName: "Engineer", raw: "um hi", polished: "Hi.",
                                  ai: .failed(RewriteFailure(message: "no", provider: provider)))

        #expect(DictationRecord(rewritten, prompt: "Clean it.").aiPrompt == "Clean it.")
        #expect(DictationRecord(rewritten, prompt: "Clean it.").output == "Hello.")
        #expect(DictationRecord(failed, prompt: "Clean it.").aiPrompt == nil)
        #expect(DictationRecord(failed, prompt: "Clean it.").output == "Hi.")
    }
}
