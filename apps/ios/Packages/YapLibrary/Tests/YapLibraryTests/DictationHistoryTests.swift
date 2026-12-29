import Foundation
import Testing
@testable import YapLibrary
import YapCore

/// The keyboard's outbox reaches `dictation_history` once per dictation, on the simulator.
struct DictationHistoryTests {
    let directory = FileManager.default.temporaryDirectory.appending(path: "history-\(UUID().uuidString)")

    func launch() throws -> LibraryStore {
        try LibraryStore(
            databaseURL: directory.appending(path: "Library/yapstack.db"),
            recordings: RecordingStore(directory: directory.appending(path: "Recordings")), phoneID: nil
        )
    }

    var outbox: DictationOutbox { DictationOutbox(directory: directory.appending(path: "Dictations")) }

    func record(_ output: String, at seconds: TimeInterval, prompt: String? = nil, rewrote: Bool = false, duration: TimeInterval? = nil) -> DictationRecord {
        DictationRecord(slotID: "3", slotName: "Engineer", raw: "um \(output)", output: output, aiPrompt: prompt,
                        aiRewrote: rewrote, createdAt: Date(timeIntervalSince1970: seconds), duration: duration)
    }

    @Test func theOutboxBecomesHistoryRowsNewestFirst() throws {
        let library = try launch()
        try outbox.post(record("First.", at: 1_796_392_800))
        try outbox.post(record("Second.", at: 1_796_392_900, prompt: "Clean it.", rewrote: true))
        try outbox.post(record("Third.", at: 1_796_393_000, prompt: "Clean it.", rewrote: false))

        let added = library.importDictations(from: outbox).added

        #expect(added.map(\.output) == ["First.", "Second.", "Third."])
        let rows = try library.dictations()
        #expect(rows.map(\.outputText) == ["Third.", "Second.", "First."])
        #expect(rows[1].inputText == "um Second.")
        // The desktop keeps the prompt whenever the slot's AI was on, and marks only real rewrites.
        #expect(!rows[0].aiEnabled && rows[0].aiPrompt == "Clean it.")
        #expect(rows[1].aiEnabled && rows[1].aiPrompt == "Clean it.")
        #expect(!rows[2].aiEnabled && rows[2].aiPrompt == nil)
        #expect(rows[2].createdAt == 1_796_392_800)
        #expect(outbox.pending().isEmpty)
    }

    @Test func aRecordHandedOverTwiceIsOneRow() throws {
        let record = record("Once.", at: 1_796_392_800)
        try outbox.post(record)
        #expect(try launch().importDictations(from: outbox).added.count == 1)

        // The same file again, as after a crash between the insert and the delete.
        try outbox.post(record)
        let library = try launch()
        #expect(library.importDictations(from: outbox).added.isEmpty)
        #expect(try library.dictations().count == 1)
    }

    @Test func aHeldDictationRewrittenLaterUpdatesItsRow() throws {
        let library = try launch()
        let held = record("Hi.", at: 1_796_392_800, prompt: "Clean it.", duration: 2.5)
        try outbox.post(held)
        library.importDictations(from: outbox)

        let rewritten = DictationRecord(id: held.id, slotID: "3", slotName: "Engineer", raw: held.raw, output: "Hello.",
                                        aiPrompt: "Clean it.", aiRewrote: true, createdAt: held.createdAt, duration: held.duration)
        try outbox.post(rewritten)
        let report = library.importDictations(from: outbox)

        #expect(report.added.isEmpty && report.updated.map(\.output) == ["Hello."])
        let rows = try library.dictations()
        #expect(rows.count == 1)
        #expect(rows[0].outputText == "Hello." && rows[0].aiEnabled && rows[0].createdAt == 1_796_392_800)
        #expect(rows[0].durationSeconds == 2.5)
    }

    @Test func deleteRemovesTheRow() throws {
        let library = try launch()
        try outbox.post(record("Gone.", at: 1_796_392_800))
        library.importDictations(from: outbox)

        try library.deleteDictation(try #require(library.dictations().first).id)

        #expect(try library.dictations().isEmpty)
    }
}
