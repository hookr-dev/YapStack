import Foundation
import Testing
@testable import YapLibrary
import YapCore

/// The library as a synced database, through the app's FFI build, on the simulator.
struct LibrarySyncTests {
    let directory = FileManager.default.temporaryDirectory.appending(path: "sync-\(UUID().uuidString)")
    var databaseURL: URL { directory.appending(path: "Library/yapstack.db") }

    func launch(phone: String? = "phone") throws -> LibraryStore {
        try LibraryStore(
            databaseURL: databaseURL, recordings: RecordingStore(directory: directory.appending(path: "Recordings")),
            phoneID: phone
        )
    }

    func recording(_ text: String) -> Recording {
        Recording(kind: .voiceNote, startedAt: Date(timeIntervalSince1970: 1_796_396_400), duration: 61, state: .transcribed(text: text))
    }

    @Test func aConvertedLibraryGoesOnWorking() async throws {
        let library = try launch()
        let kept = recording("The budget moves to March.")
        let deleted = recording("The venue moved to the east hall.")
        try library.save(kept)
        try library.save(deleted)

        #expect(try await library.convertForSync() == .converted)

        try library.rename(sessionID: kept.sessionID, to: "Budget")
        #expect(try library.saveNotes("- [ ] Ask Sam", sessionID: kept.sessionID, keepingPreviousVersion: true))
        #expect(try library.database.deleteSession(sessionId: deleted.sessionID))
        let later = recording("Saved after the conversion.")
        try library.save(later)
        for library in [library, try launch(), try launch(phone: nil)] {
            #expect(Set(try library.items().map(\.id)) == [kept.sessionID, later.sessionID])
            #expect(try library.search("budget").map(\.sessionId) == [kept.sessionID])
            #expect(try library.search("venue").isEmpty)
            #expect(try library.notes(of: kept.sessionID)?.contains("Ask Sam") == true)
        }
        #expect(try await launch().convertForSync() == .converted)
    }

    @Test func onlyTheLibraryItselfIsBackedUp() async throws {
        let library = try launch()
        #expect(try await library.convertForSync() == .converted)
        func isExcluded(_ url: URL) throws -> Bool? {
            try URL(filePath: url.path).resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup
        }
        #expect(try isExcluded(library.earlierCopyURL) == true)
        #expect(try isExcluded(library.convertingFolderURL) == true)
        #expect(try isExcluded(databaseURL) == false)

        // The app was stopped before it could say so.
        var url = library.earlierCopyURL
        var values = URLResourceValues()
        values.isExcludedFromBackup = false
        try url.setResourceValues(values)
        let leftover = library.convertingFolderURL.appending(path: "yapstack.db")
        try Data("unfinished".utf8).write(to: leftover)
        _ = try launch()
        #expect(try isExcluded(library.earlierCopyURL) == true)
        #expect(!FileManager.default.fileExists(atPath: library.convertingFolderURL.path))
    }

    @Test func theCopyIsOutOfBackupsBeforeItIsMade() async throws {
        let library = try launch()
        let conversion = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return try await library.convertForSync()
        }
        #expect(try await conversion.value == .stopped)
        let folder = URL(filePath: library.convertingFolderURL.path)
        #expect(try folder.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup == true)
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path).isEmpty)
    }

    @Test func cancellingLeavesTheLibraryAsItWas() async throws {
        let library = try launch()
        let note = recording("Still here.")
        try library.save(note)
        let conversion = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return try await library.convertForSync()
        }
        #expect(try await conversion.value == .stopped)
        #expect(!FileManager.default.fileExists(atPath: library.earlierCopyURL.path))
        #expect(try library.items().map(\.id) == [note.sessionID])
    }

    @Test func aPhoneWithoutAnIDDoesNotConvert() async throws {
        let library = try launch(phone: nil)
        await #expect(throws: LibraryError.self) { try await library.convertForSync() }
        #expect(!FileManager.default.fileExists(atPath: library.earlierCopyURL.path))
    }
}
