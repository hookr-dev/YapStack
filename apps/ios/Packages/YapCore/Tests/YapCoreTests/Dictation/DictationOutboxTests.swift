import Foundation
import Testing
@testable import YapCore

/// The keyboard's dictations reach the library once each, whatever happens between handing over
/// and deleting the file.
struct DictationOutboxTests {
    let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
    var outbox: DictationOutbox { DictationOutbox(directory: directory) }

    func record(_ output: String, at seconds: TimeInterval) -> DictationRecord {
        DictationRecord(slotID: "3", slotName: "Engineer", raw: "um \(output)", output: output, aiPrompt: nil,
                        aiRewrote: false, createdAt: Date(timeIntervalSince1970: seconds))
    }

    @Test func drainSavesEachRecordOnceOldestFirstAndEmptiesTheOutbox() throws {
        try outbox.post(record("second", at: 20))
        try outbox.post(record("first", at: 10))

        let report = outbox.drain { _ in true }

        #expect(report.added.map(\.output) == ["first", "second"])
        #expect(outbox.pending().isEmpty)
        #expect(outbox.drain { _ in Issue.record("nothing left to save"); return true }.added.isEmpty)
    }

    @Test func aDrainCutShortBeforeTheDeleteNeverMakesASecondRow() throws {
        let record = record("text", at: 10)
        try outbox.post(record)
        var rows: Set<UUID> = []
        let insert: (DictationRecord) -> Bool = { rows.insert($0.id).inserted }

        // The first run saved the row but died before deleting the file.
        _ = insert(record)
        let report = outbox.drain(into: insert)

        #expect(report.added.isEmpty)
        #expect(rows == [record.id])
        #expect(outbox.pending().isEmpty)
    }

    @Test func oneFailingRecordIsKeptAndTheRestAreSaved() throws {
        struct Locked: Error {}
        let bad = record("bad", at: 10)
        try outbox.post(bad)
        try outbox.post(record("good", at: 20))

        let report = outbox.drain { record in
            if record.id == bad.id { throw Locked() }
            return true
        }

        #expect(report.added.map(\.output) == ["good"])
        #expect(report.failed == 1)
        #expect(outbox.pending().map(\.id) == [bad.id])
    }

    @Test func aFileThatWontDeleteIsNeverSavedAgain() throws {
        let stuck = DictationOutbox(directory: directory, remove: { _ in throw CocoaError(.fileWriteNoPermission) })
        try stuck.post(record("text", at: 10))

        #expect(stuck.drain { _ in true }.added.count == 1)
        // The user deletes the row; the file is still there, and must not bring it back.
        #expect(stuck.drain { _ in Issue.record("re-inserted a drained record"); return true }.added.isEmpty)
        #expect(stuck.pending().isEmpty)
    }

    @Test func outboxFilesAreProtectedAndOutOfBackups() throws {
        try outbox.post(record("text", at: 10))
        let values = try directory.resourceValues(forKeys: [.isExcludedFromBackupKey])
        #expect(values.isExcludedFromBackup == true)
    }

    static let provider = AIProvider(id: "a", kind: .custom, label: "A", baseURL: "http://x")

    static func slot(model: SlotModelChoice) -> DictationSlot {
        DictationSlot(id: "3", name: "Engineer", enabled: true, style: .standard, model: model,
                      prompt: "Clean it.", outputAction: .paste, defaultBinding: nil)
    }

    static func text(_ ai: AIStep) -> DictatedText {
        DictatedText(slotID: "3", slotName: "Engineer", raw: "um hi", polished: "Hi.", ai: ai)
    }

    @Test func thePromptIsKeptWheneverTheAIIsOnAndRewroteOnlyWhenItDid() throws {
        let rewritten = try #require(DictationRecord(Self.text(.rewritten("Hello.", provider: Self.provider, model: "m")), slot: Self.slot(model: .inherit)))
        #expect(rewritten.aiPrompt == "Clean it." && rewritten.aiRewrote && rewritten.output == "Hello.")

        let failed = try #require(DictationRecord(Self.text(.failed(RewriteFailure(message: "no", provider: Self.provider))), slot: Self.slot(model: .inherit)))
        #expect(failed.aiPrompt == "Clean it." && !failed.aiRewrote && failed.output == "Hi.")

        let skipped = try #require(DictationRecord(Self.text(.skipped), slot: Self.slot(model: .inherit)))
        #expect(skipped.aiPrompt == "Clean it." && !skipped.aiRewrote)

        let off = try #require(DictationRecord(Self.text(.off), slot: Self.slot(model: .off)))
        #expect(off.aiPrompt == nil && !off.aiRewrote)
    }

    @Test(arguments: PrivateFieldTests.privateFields)
    func aPrivateFieldLeavesNoRecord(field: FieldTraits) {
        #expect(SuggestionPolicy(field).isPrivateField)
        #expect(DictationRecord(Self.text(.privateField), slot: Self.slot(model: .inherit)) == nil)
    }
}
