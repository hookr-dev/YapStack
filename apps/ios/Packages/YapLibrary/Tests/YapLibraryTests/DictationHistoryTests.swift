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
            recordings: RecordingStore(directory: directory.appending(path: "Recordings"))
        )
    }

    var outbox: DictationOutbox { DictationOutbox(directory: directory.appending(path: "Dictations")) }

    func record(_ output: String, at seconds: TimeInterval, prompt: String? = nil) -> DictationRecord {
        DictationRecord(slotID: "3", slotName: "Engineer", raw: "um \(output)", output: output, aiPrompt: prompt,
                        createdAt: Date(timeIntervalSince1970: seconds))
    }

    @Test func theOutboxBecomesHistoryRowsNewestFirst() throws {
        let library = try launch()
        try outbox.post(record("First.", at: 1_796_392_800))
        try outbox.post(record("Second.", at: 1_796_392_900, prompt: "Clean it."))

        let added = try library.importDictations(from: outbox)

        #expect(added.map(\.output) == ["First.", "Second."])
        let rows = try library.dictations()
        #expect(rows.map(\.outputText) == ["Second.", "First."])
        #expect(rows[0].inputText == "um Second.")
        #expect(rows[0].aiEnabled && rows[0].aiPrompt == "Clean it.")
        #expect(!rows[1].aiEnabled && rows[1].aiPrompt == nil)
        #expect(rows[1].createdAt == 1_796_392_800)
        #expect(outbox.pending().isEmpty)
    }

    @Test func aRecordHandedOverTwiceIsOneRow() throws {
        let record = record("Once.", at: 1_796_392_800)
        try outbox.post(record)
        #expect(try launch().importDictations(from: outbox).count == 1)

        // The same file again, as after a crash between the insert and the delete.
        try outbox.post(record)
        let library = try launch()
        #expect(try library.importDictations(from: outbox).isEmpty)
        #expect(try library.dictations().count == 1)
    }

    @Test func deleteRemovesTheRow() throws {
        let library = try launch()
        try outbox.post(record("Gone.", at: 1_796_392_800))
        try library.importDictations(from: outbox)

        try library.deleteDictation(try #require(library.dictations().first).id)

        #expect(try library.dictations().isEmpty)
    }
}
