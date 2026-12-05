import Foundation
import Testing
@testable import YapLibrary
import YapCore

/// The library on the desktop's schema, through the `full` FFI build, on the simulator.
struct LibraryStoreTests {
    static let repo = URL(fileURLWithPath: #filePath)
        .appending(path: "../../../../../../..")
        .standardized

    let directory = FileManager.default.temporaryDirectory.appending(path: "library-\(UUID().uuidString)")
    var recordings: RecordingStore { RecordingStore(directory: directory.appending(path: "Recordings")) }
    var databaseURL: URL { directory.appending(path: "Library/yapstack.db") }

    /// A fresh `LibraryStore` over the same files, as the next launch builds it.
    func launch() throws -> LibraryStore {
        try LibraryStore(databaseURL: databaseURL, recordings: recordings)
    }

    func recording(_ text: String?, kind: RecordingKind = .voiceNote, minutesAgo: Double = 0, pinned: Bool = false) -> Recording {
        Recording(
            kind: kind, startedAt: Date(timeIntervalSince1970: 1_796_396_400 - minutesAgo * 60), duration: 61,
            state: text.map { .transcribed(text: $0) } ?? .transcriptionFailed(.recognitionFailed), isPinned: pinned
        )
    }

    func writeAudio(_ recording: Recording) throws {
        try FileManager.default.createDirectory(at: recordings.directory, withIntermediateDirectories: true)
        try Data(recording.id.uuidString.utf8).write(to: recordings.audioURL(for: recording))
    }

    // MARK: The desktop's search rule

    struct FtsCase: Decodable {
        let query: String
        let match: String?
    }

    @Test func ftsMatchFollowsTheDesktopsVectors() throws {
        let cases = try JSONDecoder().decode(
            [FtsCase].self,
            from: Data(contentsOf: Self.repo.appending(path: "crates/yapstack-library/vectors/fts_match.json"))
        )
        #expect(cases.count >= 10)
        for c in cases {
            #expect(ftsMatch(query: c.query) == c.match, "query \(c.query.debugDescription)")
        }
    }

    @Test func everyVectorQuerySearchesWithoutError() throws {
        let library = try launch()
        try library.save(recording("We agreed on the export format, don't change v1.2 or the café."))
        let cases = try JSONDecoder().decode(
            [FtsCase].self,
            from: Data(contentsOf: Self.repo.appending(path: "crates/yapstack-library/vectors/fts_match.json"))
        )
        for c in cases {
            let matches = try library.search(c.query)
            if c.match == nil { #expect(matches.isEmpty) }
        }
        #expect(try library.search("export format").count == 1)
        #expect(try library.search("cafe").count == 1)
    }

    // MARK: Saving

    @Test func aSavedRecordingLeavesTheIndexAndKeepsItsAudio() throws {
        let library = try launch()
        let note = recording("Tell Sam the venue moved to the east hall.", pinned: true)
        try recordings.upsert(note)
        try writeAudio(note)

        try library.save(note)

        #expect(try recordings.load().isEmpty)
        let item = try #require(try library.items().first)
        #expect(item.id == note.sessionID)
        #expect(item.title == "Tell Sam the venue moved to the east hall")
        #expect(item.startedAt == note.startedAt)
        #expect(item.duration == 61)
        #expect(item.isPinned)
        #expect(item.kind == .voiceNote)
        #expect(item.status == .saved)
        #expect(try library.transcriptText(of: note.sessionID) == "Tell Sam the venue moved to the east hall.")
        #expect(library.audioURL(of: note.sessionID) == recordings.audioURL(for: note))
    }

    @Test func searchFindsSavedTranscriptsAndTitles() throws {
        let library = try launch()
        let budget = recording("The budget moves to March.", kind: .meeting, minutesAgo: 10)
        let venue = recording("The venue moved to the east hall.", minutesAgo: 5)
        try library.save(budget)
        try library.save(venue)

        #expect(try library.search("budget").map(\.sessionId) == [budget.sessionID])
        #expect(try library.search("Meeting").map(\.sessionId) == [budget.sessionID])
        #expect(try library.search("moved").count == 2)
        #expect(try library.search("zebra").isEmpty)
        #expect(try library.search("budget").first?.snippet.contains("budget") == true)
    }

    @Test func pinAndDeleteReachTheDatabaseAndTheAudio() throws {
        let library = try launch()
        let note = recording("Pick up the prints before six.")
        try writeAudio(note)
        try library.save(note)

        try library.setPinned(true, sessionID: note.sessionID)
        #expect(try library.items().first?.isPinned == true)

        try library.delete(sessionID: note.sessionID)
        #expect(try library.items().isEmpty)
        #expect(try library.search("prints").isEmpty)
        #expect(!FileManager.default.fileExists(atPath: recordings.audioURL(for: note).path))
        #expect(try RecordingKinds(directory: recordings.directory).load().isEmpty)
    }

    @Test func notesReadAsMarkdown() throws {
        let library = try launch()
        let note = recording("Words.")
        try library.save(note)
        #expect(try library.notes(of: note.sessionID) == nil)
        try library.database.upsertNote(sessionId: note.sessionID, html: "<h2>Plan</h2><p>Ship <strong>Friday</strong></p>")
        #expect(try library.notes(of: note.sessionID) == "## Plan\n\nShip **Friday**")
    }

    // MARK: The one-time import, cut short and relaunched

    /// The JSON index from before the library database: transcribed recordings move, everything
    /// else stays. A first launch is cut short at each step a crash can stop a save, then the app
    /// launches again; every recording ends up in exactly one place, once, with its audio.
    @Test func anImportCutShortFinishesOnTheNextLaunch() throws {
        let committed = recording("Committed before the crash.", kind: .meeting, minutesAgo: 50)
        let kindOnly = recording("Only its kind was written.", minutesAgo: 40, pinned: true)
        let untouched = recording("Never reached.", minutesAgo: 30)
        let failed = recording(nil, kind: .meeting, minutesAgo: 20)
        var interrupted = recording(nil, minutesAgo: 10)
        interrupted.state = .interrupted
        let all = [committed, kindOnly, untouched, failed, interrupted]
        for r in all {
            try recordings.upsert(r)
            try writeAudio(r)
        }

        do {
            // The first launch: one session committed but its index entry not yet removed, and one
            // save stopped after its kind. Then the process dies.
            let first = try launch()
            #expect(try first.database.insertRecordedSession(
                session: LibraryStore.session(committed, transcript: "Committed before the crash.")
            ))
            try RecordingKinds(directory: recordings.directory).set(kindOnly.kind, for: kindOnly.sessionID)
        }

        let second = try launch()
        #expect(try second.importTranscribed() == 3)

        #expect(try recordings.load().map(\.id) == [interrupted.id, failed.id])
        let saved = try second.items()
        #expect(saved.map(\.id) == [untouched.sessionID, kindOnly.sessionID, committed.sessionID])
        #expect(saved.map(\.kind) == [.voiceNote, .voiceNote, .meeting])
        #expect(saved.map(\.isPinned) == [false, true, false])
        #expect(try second.transcript(of: committed.sessionID).count == 1)
        #expect(try second.transcriptText(of: kindOnly.sessionID) == "Only its kind was written.")
        for r in all {
            #expect(FileManager.default.fileExists(atPath: recordings.audioURL(for: r).path))
        }

        let third = try launch()
        #expect(try third.importTranscribed() == 0)
        #expect(try third.items().count == 3)
    }

    @Test func aSaveWithoutATranscriptChangesNothing() throws {
        let library = try launch()
        let failed = recording(nil)
        try recordings.upsert(failed)
        try library.save(failed)
        #expect(try recordings.load() == [failed])
        #expect(try library.items().isEmpty)
    }
}

/// Typed notes and notes edited on the iPhone, saved in the desktop editor's HTML.
struct LibraryNotesTests {
    let directory = FileManager.default.temporaryDirectory.appending(path: "notes-\(UUID().uuidString)")

    func launch() throws -> LibraryStore {
        try LibraryStore(
            databaseURL: directory.appending(path: "Library/yapstack.db"),
            recordings: RecordingStore(directory: directory.appending(path: "Recordings"))
        )
    }

    @Test func aTypedNoteIsListedWithItsPenAndTitle() throws {
        let library = try launch()
        let id = try library.createTypedNote()
        let items = try library.items()
        #expect(items.map(\.id) == [id])
        #expect(items[0].isTypedNote)
        #expect(items[0].title == "Untitled Note")
        #expect(items[0].duration == nil)
        try library.rename(sessionID: id, to: "Groceries")
        #expect(try library.items()[0].title == "Groceries")
    }

    @Test func notesSaveFromMarkdownAndSurviveARelaunch() throws {
        let id = try launch().createTypedNote()
        let markdown = "## Plan\n\n- [ ] Ship **Friday**\n- [x] Book the room"
        #expect(try launch().saveNotes(markdown, sessionID: id, keepingPreviousVersion: true))
        #expect(try !launch().saveNotes(markdown, sessionID: id, keepingPreviousVersion: true))
        #expect(try launch().notes(of: id) == markdown)
        #expect(try launch().search("friday").map(\.sessionId) == [id])
    }

    @Test func exportIsOneMarkdownDocument() throws {
        let library = try launch()
        let recording = Recording(
            kind: .voiceNote, startedAt: Date(timeIntervalSince1970: 1_796_396_400), duration: 12,
            state: .transcribed(text: "Pick up the prints before six.")
        )
        try library.save(recording)
        try library.saveNotes("- [ ] Prints", sessionID: recording.sessionID, keepingPreviousVersion: false)
        let markdown = try library.exportMarkdown(of: recording.sessionID, title: "Errands")
        #expect(markdown.hasPrefix("# Errands\n\n- [ ] Prints\n\n## Transcript\n\n**"))
        #expect(markdown.hasSuffix(":** Pick up the prints before six.\n"))
        #expect(LibraryStore.exportFileName(title: "Q4: plan/budget?") == "Q4 planbudget.md")
        #expect(LibraryStore.exportFileName(title: " / ") == "Untitled.md")
    }
}
