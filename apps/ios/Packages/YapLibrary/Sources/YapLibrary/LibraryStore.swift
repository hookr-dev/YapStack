import Foundation
import YapCore
// The generated bindings are this package's API for rows, matches and turns.
@_exported import YapMobileFFI

extension DictationEntry: Identifiable {}

/// The iPhone's library, in the desktop's `yapstack.db` schema through the Rust FFI. Finished
/// transcripts live here; recordings still on their way to one stay in the device-local
/// `RecordingStore`, and every recording's audio stays a device-local file named by its id.
public final class LibraryStore: Sendable {
    public let database: LibraryDatabase
    public let recordings: RecordingStore
    let kinds: RecordingKinds

    /// Opens, creating if needed, the database at `databaseURL` and applies its migrations.
    public init(databaseURL: URL, recordings: RecordingStore) throws {
        database = try LibraryDatabase.open(path: databaseURL.path)
        self.recordings = recordings
        kinds = RecordingKinds(directory: recordings.directory)
    }

    // MARK: Reads

    public func items() throws -> [LibraryEntry] {
        let kinds = try kinds.load()
        return try database.sessions().map { row in
            LibraryEntry(
                id: row.id, title: row.title, startedAt: Date(timeIntervalSince1970: TimeInterval(row.startedAt)),
                duration: row.durationSeconds, isPinned: row.pinned, isTypedNote: row.noteOnly, kind: kinds[row.id],
                status: .saved
            )
        }
    }

    /// Full-text search, best session first. Empty when the query has no searchable words.
    public func search(_ query: String) throws -> [SearchMatch] {
        try database.search(query: query)
    }

    public func transcript(of sessionID: String) throws -> [TranscriptTurn] {
        try database.transcript(sessionId: sessionID)
    }

    /// The transcript as plain text, a paragraph per turn, for Copy and Share.
    public func transcriptText(of sessionID: String) throws -> String {
        try transcript(of: sessionID).map(\.text).joined(separator: "\n\n")
    }

    public func notes(of sessionID: String) throws -> String? {
        try database.noteMarkdown(sessionId: sessionID)
    }

    /// The session as one Markdown document: its title, its notes, then its transcript with the
    /// desktop export's `**Speaker:** text` turns.
    public func exportMarkdown(of sessionID: String, title: String) throws -> String {
        var parts = ["# \(title.isEmpty ? "Untitled" : title)"]
        if let notes = try notes(of: sessionID) { parts.append(notes) }
        let turns = try transcript(of: sessionID)
        if !turns.isEmpty {
            parts.append("## Transcript")
            parts += turns.map { "**\($0.speaker):** \($0.text)" }
        }
        return parts.joined(separator: "\n\n") + "\n"
    }

    /// The export's file name: the title without the characters file systems refuse, as the
    /// desktop's export names its files.
    public static func exportFileName(title: String) -> String {
        let stem = title.filter { !"/\\:*?\"<>|".contains($0) }.trimmingCharacters(in: .whitespaces)
        return (stem.isEmpty ? "Untitled" : stem) + ".md"
    }

    /// The session's audio, when it was recorded on this iPhone and the file is still here.
    public func audioURL(of sessionID: String) -> URL? {
        guard let id = UUID(uuidString: sessionID) else { return nil }
        let url = recordings.audioURL(id: id)
        return FileManager.default.fileExists(atPath: url.path) ? url : nil
    }

    // MARK: Writes

    /// Moves a transcribed recording from the device-local index into the database. Each step can
    /// be cut short and run again: the kind is written first, the session and its transcript commit
    /// together and are skipped once saved, and the index entry goes last, keeping the audio.
    public func save(_ recording: Recording) throws {
        guard case .transcribed(let text) = recording.state else { return }
        try kinds.set(recording.kind, for: recording.sessionID)
        try database.insertRecordedSession(session: Self.session(recording, transcript: text))
        try recordings.removeEntry(recording.id)
    }

    /// Saves every transcribed recording the device-local index still holds: the first launch's
    /// import of `recordings.json`, and any save a previous run didn't finish. Returns how many moved.
    @discardableResult
    public func importTranscribed() throws -> Int {
        var moved = 0
        for recording in try recordings.load() {
            guard case .transcribed = recording.state else { continue }
            try save(recording)
            moved += 1
        }
        return moved
    }

    /// The desktop's name for a note nobody has titled yet.
    public static let newNoteTitle = "Untitled Note"

    /// Creates a typed note, as the desktop's New note does, and returns its id.
    public func createTypedNote() throws -> String {
        try database.createTypedNote(title: Self.newNoteTitle)
    }

    public func rename(sessionID: String, to title: String) throws {
        try database.renameSession(sessionId: sessionID, title: title)
    }

    /// Saves the notes from Markdown. False when the stored note already said that. With
    /// `keepingPreviousVersion`, the note it replaces is kept in the note's version history.
    @discardableResult
    public func saveNotes(_ markdown: String, sessionID: String, keepingPreviousVersion: Bool) throws -> Bool {
        try database.saveNoteMarkdown(sessionId: sessionID, markdown: markdown, keepPreviousVersion: keepingPreviousVersion)
    }

    // MARK: Dictations

    /// The keyboard's dictations, newest first.
    public func dictations() throws -> [DictationEntry] {
        try database.dictations()
    }

    /// Saves the dictations the keyboard left in the outbox. Each is saved once, whatever the
    /// outbox hands over. Returns the ones that were new, oldest first.
    @discardableResult
    public func importDictations(from outbox: DictationOutbox) throws -> [DictationRecord] {
        var added: [DictationRecord] = []
        try outbox.drain { record in
            let isNew = try database.insertDictation(entry: DictationEntry(
                id: record.id.uuidString.lowercased(), slotId: record.slotID, slotName: record.slotName,
                inputText: record.raw, outputText: record.output, aiEnabled: record.aiPrompt != nil,
                aiPrompt: record.aiPrompt, createdAt: Int64(record.createdAt.timeIntervalSince1970.rounded(.down))
            ))
            if isNew { added.append(record) }
            return isNew
        }
        return added
    }

    public func deleteDictation(_ id: String) throws {
        _ = try database.deleteDictation(id: id)
    }

    public func setPinned(_ pinned: Bool, sessionID: String) throws {
        try database.setPinned(sessionId: sessionID, pinned: pinned)
    }

    /// Deletes the session and, when it was recorded here, its audio.
    public func delete(sessionID: String) throws {
        let audio = audioURL(of: sessionID)
        _ = try database.deleteSession(sessionId: sessionID)
        if let audio { try FileManager.default.removeItem(at: audio) }
        try kinds.remove(sessionID)
    }

    /// One segment holding the whole transcript: the on-device recognizer gives no timings.
    static func session(_ recording: Recording, transcript: String) -> RecordedSession {
        RecordedSession(
            id: recording.sessionID,
            title: recording.title,
            startedAt: Int64(recording.startedAt.timeIntervalSince1970.rounded(.down)),
            durationSeconds: recording.duration,
            pinned: recording.isPinned,
            segments: [
                TranscriptSegment(
                    id: UUID().uuidString.lowercased(), text: transcript, offsetSeconds: 0,
                    durationSeconds: recording.duration
                ),
            ]
        )
    }
}
