import Foundation
import Testing
@testable import YapCore

struct RecordingStoreTests {
    let store = RecordingStore(
        directory: FileManager.default.temporaryDirectory.appending(path: "recordings-\(UUID().uuidString)")
    )

    @Test func newestRecordingComesFirstAndUpdatesInPlace() throws {
        let older = Recording(kind: .meeting, startedAt: Date(timeIntervalSince1970: 1_800_000_000))
        let newer = Recording(kind: .voiceNote, startedAt: Date(timeIntervalSince1970: 1_800_000_100))
        try store.upsert(older)
        try store.upsert(newer)

        var finished = older
        finished.duration = 2_880
        finished.state = .transcriptionFailed(.speechModelMissing)
        try store.upsert(finished)

        #expect(try store.load() == [newer, finished])
    }

    @Test func recordingLeftCapturingIsRecoveredOnceAsInterrupted() throws {
        let killed = Recording(kind: .meeting, startedAt: Date(), duration: 42)
        try store.upsert(killed)

        #expect(try store.recoverInterrupted().map(\.id) == [killed.id])
        #expect(try store.load().first?.state == .interrupted)
        #expect(try store.load().first?.duration == 42)
        #expect(try store.recoverInterrupted().isEmpty)
    }

    @Test func recordingLeftTranscribingFailsOnceAsAppClosed() throws {
        let stopped = Recording(kind: .voiceNote, startedAt: Date(), duration: 9, state: .transcribing)
        try store.upsert(stopped)

        #expect(try store.recoverInterrupted().map(\.id) == [stopped.id])
        #expect(try store.load().first?.state == .transcriptionFailed(.appClosed))
        #expect(try store.load().first?.state.needsTranscript == true)
        #expect(try store.recoverInterrupted().isEmpty)
    }

    @Test func aRecordingClosedMidTranscriptIsRetriedAtLaunchOnce() throws {
        try store.upsert(Recording(kind: .meeting, startedAt: Date(), duration: 600, state: .transcribing))

        var recovered = try #require(store.recoverInterrupted().first)
        #expect(recovered.retriesAtLaunch)

        // The launch transcribes it again, and the app closes mid-transcript a second time.
        recovered.retriedAtLaunch = true
        recovered.state = .transcribing
        try store.upsert(recovered)

        let again = try #require(store.recoverInterrupted().first)
        #expect(again.state == .transcriptionFailed(.appClosed))
        #expect(!again.retriesAtLaunch)
        #expect(try store.load().first?.retriedAtLaunch == true)
    }

    @Test func otherFailuresAreNotRetriedAtLaunch() {
        for failure in TranscriptionFailure.allCases where failure != .appClosed {
            #expect(!Recording(kind: .voiceNote, startedAt: Date(), state: .transcriptionFailed(failure)).retriesAtLaunch)
        }
    }

    @Test func anIndexFromBeforeLaunchRetriesReadsAsNotRetried() throws {
        let json = """
        [{"id":"8F14E45F-CEEA-467A-9B6F-BD8B2C7E2A11","kind":"meeting","startedAt":"2026-12-01T10:00:00Z",
          "duration":12,"state":{"transcriptionFailed":{"_0":"appClosed"}}}]
        """
        let recordings = try JSONDecoder.capture.decode([Recording].self, from: Data(json.utf8))
        #expect(recordings.first?.retriedAtLaunch == false)
    }

    @Test func everyFailureSaysTheAudioIsSaved() {
        for failure in TranscriptionFailure.allCases {
            #expect(RecordingState.transcriptionFailed(failure).statusLine.contains("Audio saved"))
        }
    }

    @Test func savedAudioWithoutTranscriptAsksForOne() {
        #expect(RecordingState.interrupted.needsTranscript)
        #expect(RecordingState.transcriptionFailed(.speechModelMissing).needsTranscript)
        #expect(!RecordingState.transcribed(text: "hi").needsTranscript)
        #expect(!RecordingState.capturing.needsTranscript)
        #expect(!RecordingState.transcribing.needsTranscript)
    }

    @Test func deleteRemovesTheEntryAndItsAudio() throws {
        let recording = Recording(kind: .voiceNote, startedAt: Date())
        try store.upsert(recording)
        try Data([0, 1, 2]).write(to: store.audioURL(for: recording))

        try store.delete(recording)

        #expect(try store.load().isEmpty)
        #expect(!FileManager.default.fileExists(atPath: store.audioURL(for: recording).path))
    }

    @Test func pinSurvivesTheIndexRoundTrip() throws {
        var recording = Recording(kind: .meeting, startedAt: Date(timeIntervalSince1970: 1_800_000_000), duration: 60, state: .transcribed(text: "hi"))
        try store.upsert(recording)
        #expect(try store.load().first?.isPinned == false)

        recording.isPinned = true
        try store.upsert(recording)
        #expect(try store.load() == [recording])

        recording.isPinned = false
        try store.upsert(recording)
        #expect(try store.load().first?.isPinned == false)
    }

    @Test func indexWrittenBeforePinningLoadsUnpinned() throws {
        let legacy = """
        [{"id":"6F9619FF-8B86-D011-B42D-00C04FC964FF","kind":"voiceNote","startedAt":"2027-01-15T08:00:00Z",\
        "duration":12,"state":{"transcribed":{"text":"Buy milk"}}}]
        """
        try FileManager.default.createDirectory(at: store.directory, withIntermediateDirectories: true)
        try Data(legacy.utf8).write(to: store.directory.appending(path: "recordings.json"))

        let loaded = try store.load()
        #expect(loaded.count == 1)
        #expect(loaded.first?.isPinned == false)
        #expect(loaded.first?.state == .transcribed(text: "Buy milk"))
        #expect(loaded.first?.duration == 12)
    }

    @Test func removingAnEntryKeepsTheAudio() throws {
        let recording = Recording(kind: .voiceNote, startedAt: Date(), duration: 3, state: .transcribed(text: "hi"))
        try store.upsert(recording)
        try FileManager.default.createDirectory(at: store.directory, withIntermediateDirectories: true)
        try Data([1, 2, 3]).write(to: store.audioURL(for: recording))

        #expect(try store.removeEntry(recording.id).isEmpty)
        #expect(try store.load().isEmpty)
        #expect(store.audioURL(id: recording.id) == store.audioURL(for: recording))
        #expect(FileManager.default.fileExists(atPath: store.audioURL(for: recording).path))
    }

    @Test func kindsAreKeptBySessionID() throws {
        let kinds = RecordingKinds(directory: store.directory)
        #expect(try kinds.load().isEmpty)
        try kinds.set(.meeting, for: "a")
        try kinds.set(.voiceNote, for: "b")
        try kinds.remove("a")
        try kinds.remove("missing")
        #expect(try kinds.load() == ["b": .voiceNote])
    }
}

struct RecordingJournalTests {
    let directory = FileManager.default.temporaryDirectory.appending(path: "journal-\(UUID().uuidString)")

    @Test func entriesReadNewestFirst() throws {
        let journal = RecordingJournal(directory: directory)
        let id = UUID()
        try journal.append(.started(.meeting), recordingID: id, at: Date(timeIntervalSince1970: 1))
        try journal.append(.stopped, recordingID: id, at: Date(timeIntervalSince1970: 2))

        #expect(try journal.entries().map(\.event) == [.stopped, .started(.meeting)])
        #expect(try journal.entries().first?.event.phrase == "Stopped and saved")
    }

    @Test func keepsOnlyTheNewestEntriesUpToCapacity() throws {
        let journal = RecordingJournal(directory: directory, capacity: 3)
        for event in [JournalEvent.started(.voiceNote), .pausedByUser, .resumed, .stopped] {
            try journal.append(event, recordingID: nil)
        }

        #expect(try journal.entries().map(\.event) == [.stopped, .resumed, .pausedByUser])
    }

    @Test func isExcludedFromBackup() throws {
        let journal = RecordingJournal(directory: directory)
        try journal.append(.microphoneDenied, recordingID: nil)

        #expect(try journal.fileURL.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup == true)
    }
}

struct RecordingOriginTests {
    @Test func indexesWithoutAnOriginReadAsApp() throws {
        let json = #"{"id":"\#(UUID().uuidString)","kind":"voiceNote","startedAt":"2026-12-04T10:00:00Z","duration":3,"state":{"interrupted":{}}}"#
        let recording = try JSONDecoder.capture.decode(Recording.self, from: Data(json.utf8))
        #expect(recording.origin == .app)
    }

    @Test func aKeyboardRecordingIsTitledAsOneUntilItHasWords() throws {
        var recording = Recording(kind: .voiceNote, startedAt: Date(), state: .transcribing, origin: .keyboard)
        #expect(recording.title.hasPrefix("Keyboard recording, "))
        recording.state = .transcribed(text: "Pick up the prints")
        #expect(recording.title == "Pick up the prints")
        let decoded = try JSONDecoder.capture.decode(Recording.self, from: JSONEncoder.capture.encode(recording))
        #expect(decoded.origin == .keyboard)
    }
}
