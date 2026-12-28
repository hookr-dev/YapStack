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
        let record = record("text", at: 10)
        try outbox.post(record)
        let values = try directory.resourceValues(forKeys: [.isExcludedFromBackupKey])
        #expect(values.isExcludedFromBackup == true)
        // The simulator accepts the option but records no protection class; only a device does.
        #if os(iOS) && !targetEnvironment(simulator)
        let file = directory.appending(path: "\(record.id.uuidString).json")
        let protection = try FileManager.default.attributesOfItem(atPath: file.path)[.protectionKey] as? FileProtectionType
        #expect(protection == .complete)
        #endif
    }

    @Test func aNewerVersionOfADrainedRecordStillReachesTheLibrary() throws {
        let stuck = DictationOutbox(directory: directory, remove: { _ in throw CocoaError(.fileWriteNoPermission) })
        let first = record("Hi.", at: 10)
        try stuck.post(first)
        #expect(stuck.drain { _ in true }.added.count == 1)

        let rewritten = DictationRecord(id: first.id, slotID: "3", slotName: "Engineer", raw: first.raw, output: "Hello.",
                                        aiPrompt: "Clean it.", aiRewrote: true, createdAt: first.createdAt)
        try stuck.post(rewritten)
        let report = stuck.drain { _ in false }

        #expect(report.added.isEmpty)
        #expect(report.updated.map(\.output) == ["Hello."])
    }

    /// The keyboard can leave a file just before the app updates.
    @Test func aRecordWrittenBeforeLengthsWereKeptStillDrains() throws {
        let old = record("text", at: 10)
        try outbox.post(old)
        let file = directory.appending(path: "\(old.id.uuidString).json")
        #expect(!String(decoding: try Data(contentsOf: file), as: UTF8.self).contains("duration"))

        let added = outbox.drain { _ in true }.added

        #expect(added == [old] && added.first?.duration == nil)
    }

    @Test func aHeldDictationFromAPrivateFieldLeavesNoRecordInANormalField() {
        let slot = Self.slot(model: .inherit)
        let fromPrivate = RewriteInput(raw: "um hi", polished: "Hi.", slot: slot, config: AIConfig(), startedInPrivateField: true, duration: 2.5)
        let fromNormal = RewriteInput(raw: "um hi", polished: "Hi.", slot: slot, config: AIConfig(), startedInPrivateField: false, duration: 2.5)

        #expect(DictationRecord(fromPrivate, ai: .skipped, fieldNowPrivate: false) == nil)
        #expect(DictationRecord(fromNormal, ai: .skipped, fieldNowPrivate: true) == nil)
        let record = DictationRecord(fromNormal, ai: .skipped, fieldNowPrivate: false)
        #expect(record?.id == fromNormal.id && record?.createdAt == fromNormal.createdAt && record?.duration == 2.5)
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

struct RecentsReplaceTests {
    @Test func aRewrittenDictationReplacesItsRecentsEntryInPlace() throws {
        let exchange = DictationExchange(directory: FileManager.default.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory))
        let now = Date()
        let held = now.addingTimeInterval(-60)
        try exchange.remember("Hi.", now: held)
        try exchange.remember("Other.", now: now)

        try exchange.replaceRecent(createdAt: held, with: "Hello.")
        try exchange.replaceRecent(createdAt: now.addingTimeInterval(-5), with: "Nobody.")

        #expect(exchange.recent.read()?.map(\.text) == ["Other.", "Hello."])
    }
}
